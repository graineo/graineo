//! Develop settings as Camera Raw settings (namespace `crs`) in the sidecar, so that other programs that read them
//! (Lightroom, Camera Raw, Bridge) open a photo edited in graineo with similar settings.
//!
//! The single owner of this part of the sidecar text. The library itself knows no develop settings: what the values
//! are comes from a mapper the app registers once at start ([`register`], in `rawdev::crs_out`); here they are put
//! into the packet. Written only with both options on (`writeSidecars` and [`SETTING`], default off).
//!
//! Foreign values are never overwritten: a packet that already carries `crs:` fields without our marker
//! ([`MARKER`]) – e.g. written by Lightroom – stays as it is. Our own block is recognised by the marker and replaced
//! on every write, and removed when the option is off or the photo has no own settings any more.

use std::path::Path;
use std::sync::OnceLock;

/// Setting (`settings.json`): also write the develop settings as Camera Raw settings. Default off.
pub const SETTING: &str = "writeCameraRawSettings";

/// Marker attribute: the `crs:` fields of this packet were written by graineo.
pub const MARKER: &str = "graineo:CameraRawSettings";
/// Marker attribute: graineo also wrote `tiff:Orientation` (a rotation made in graineo).
const ORIENTATION_MARKER: &str = "graineo:CameraRawOrientation";
const NS_CRS: &str = "http://ns.adobe.com/camera-raw-settings/1.0/";
const NS_TIFF: &str = "http://ns.adobe.com/tiff/1.0/";

/// Camera Raw settings of one photo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Crs {
    /// simple values, name without prefix (`Exposure2012`) and value as written
    pub attrs: Vec<(String, String)>,
    /// ordered lists (point curves), name without prefix and entries (`"64, 43"`)
    pub seqs: Vec<(String, Vec<String>)>,
    /// EXIF orientation (1, 6, 3, 8) to write as `tiff:Orientation`; `None` = the camera's, nothing written
    pub orientation: Option<u8>,
}

/// What the mapper is given about a photo.
pub struct Source<'a> {
    pub path: &'a Path,
    /// format as the library stores it (`CR3`, `RAF`, `X3F`, `JPG` …)
    pub format: &'a str,
    /// EXIF orientation of the file (1–8), if known
    pub orientation: Option<i64>,
    /// the photo's own develop settings (JSON as stored in the library)
    pub settings: &'a str,
}

/// Develop settings → Camera Raw settings; `None`: nothing to write for this photo (format other programs do not
/// develop, settings not readable).
pub type Mapper = fn(&Source) -> Option<Crs>;

static MAPPER: OnceLock<Mapper> = OnceLock::new();

/// Register the mapper (the app, once at start; later calls are ignored).
pub fn register(m: Mapper) {
    let _ = MAPPER.set(m);
}

/// Is the option on (both settings; `GRAINEO_LIBRARY_CRS=1/0` overrides the second for tests)?
pub fn enabled() -> bool {
    match std::env::var("GRAINEO_LIBRARY_CRS").as_deref() {
        Ok("1") => return true,
        Ok("0") => return false,
        _ => {}
    }
    crate::settings::value(SETTING).as_bool() == Some(true)
}

/// Switch the option.
pub fn set_enabled(on: bool) -> Result<(), String> {
    crate::settings::set_checked(SETTING, serde_json::Value::Bool(on))
}

/// The Camera Raw settings of a photo through the registered mapper (`None` without a mapper).
pub fn of(src: &Source) -> Option<Crs> {
    MAPPER.get().and_then(|m| m(src))
}

/// Does the packet carry `crs:` fields that graineo did not write?
pub fn has_foreign(text: &str) -> bool {
    has_crs(text) && !text.contains(&format!("{MARKER}=\"1\""))
}

fn has_crs(text: &str) -> bool {
    let mut rest = text;
    while let Some(i) = rest.find("crs:") {
        // the namespace declaration `xmlns:crs=` is no field
        if !rest[..i].ends_with("xmlns:") {
            return true;
        }
        rest = &rest[i + 4..];
    }
    false
}

/// `text` with our Camera Raw block set to `crs` (`None`: our block removed). A packet with foreign `crs:` fields is
/// returned unchanged. `Err`: not a readable packet.
pub fn apply(text: &str, crs: Option<&Crs>) -> Result<String, String> {
    if has_foreign(text) || crs.is_none() && !has_crs(text) && !text.contains(MARKER) {
        return Ok(text.to_string());
    }
    let d = text.find("<rdf:Description").ok_or("kein lesbares XMP")?;
    let tag_end = d + text[d..].find('>').ok_or("XMP unvollständig")?;
    let itself = text.as_bytes()[tag_end - 1] == b'/';
    let mut tag = text[d..if itself { tag_end - 1 } else { tag_end }].to_string();
    let (body, rest) = if itself {
        (String::new(), &text[tag_end + 1..])
    } else {
        let e = tag_end + 1 + crate::xmp::description_end(&text[tag_end + 1..]).ok_or("XMP unvollständig")?;
        (text[tag_end + 1..e].to_string(), &text[e + "</rdf:Description>".len()..])
    };
    // remove our block: every crs field (only ours exist here), the markers and our orientation
    if tag.contains(&format!("{ORIENTATION_MARKER}=\"1\"")) {
        tag = crate::xmp::remove_attr(&tag, "tiff:Orientation");
    }
    tag = remove_crs_attrs(&tag);
    tag = crate::xmp::remove_attr(&crate::xmp::remove_attr(&tag, MARKER), ORIENTATION_MARKER);
    let mut body = remove_crs_elements(&body);
    if let Some(c) = crs {
        if !text.contains("xmlns:crs=") {
            tag.push_str(&format!("\n    xmlns:crs=\"{NS_CRS}\""));
        }
        if !text.contains(&format!("xmlns:{}=", crate::XMP_PREFIX)) && !tag.contains(&format!("xmlns:{}=", crate::XMP_PREFIX)) {
            tag.push_str(&format!("\n    xmlns:{}=\"{}\"", crate::XMP_PREFIX, crate::XMP_NS));
        }
        tag.push_str(&format!("\n   {MARKER}=\"1\""));
        for (k, v) in &c.attrs {
            tag.push_str(&format!("\n   crs:{k}=\"{}\"", esc(v)));
        }
        // a rotation made in graineo: only where no foreign orientation stands
        if let Some(o) = c.orientation.filter(|_| !tag.contains("tiff:Orientation=") && !body.contains("<tiff:Orientation>")) {
            if !text.contains("xmlns:tiff=") {
                tag.push_str(&format!("\n    xmlns:tiff=\"{NS_TIFF}\""));
            }
            tag.push_str(&format!("\n   tiff:Orientation=\"{o}\"\n   {ORIENTATION_MARKER}=\"1\""));
        }
        let mut new = String::new();
        for (k, entries) in &c.seqs {
            let li: String = entries.iter().map(|e| format!("\n     <rdf:li>{}</rdf:li>", esc(e))).collect();
            new.push_str(&format!("\n   <crs:{k}>\n    <rdf:Seq>{li}\n    </rdf:Seq>\n   </crs:{k}>"));
        }
        body = format!("{}{new}", body.trim_end());
    }
    let body = if itself && body.trim().is_empty() { "\n  ".to_string() } else { format!("{}\n  ", body.trim_end()) };
    Ok(format!("{}{tag}>{body}</rdf:Description>{rest}", &text[..d]))
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The description's tag without its `crs:Name="…"` attributes (the namespace declaration stays).
fn remove_crs_attrs(tag: &str) -> String {
    let mut t = tag.to_string();
    let mut from = 0;
    while let Some(r) = t[from..].find("crs:") {
        let i = from + r;
        if t[..i].ends_with("xmlns:") {
            from = i + 4;
            continue;
        }
        let name_end = t[i + 4..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).map_or(t.len(), |e| i + 4 + e);
        let name = t[i..name_end].to_string();
        let before = t.len();
        t = crate::xmp::remove_attr(&t, &name);
        if t.len() == before {
            from = name_end;
        }
    }
    t
}

/// The body without its `crs:` elements (outermost first, so nested fields go with their parent).
fn remove_crs_elements(body: &str) -> String {
    let mut b = body.to_string();
    let mut from = 0;
    while let Some(r) = b[from..].find("<crs:") {
        let a = from + r;
        let name_end = b[a + 1..].find(|c: char| c.is_whitespace() || c == '>' || c == '/').map_or(b.len(), |e| a + 1 + e);
        let name = b[a + 1..name_end].to_string();
        let open_end = match b[a..].find('>') {
            Some(e) => a + e,
            None => break,
        };
        let end = if b.as_bytes()[open_end - 1] == b'/' {
            open_end + 1
        } else {
            match b[open_end..].find(&format!("</{name}>")) {
                Some(e) => open_end + e + name.len() + 3,
                None => {
                    from = open_end;
                    continue;
                }
            }
        };
        let mut start = a;
        while start > 0 && b.as_bytes()[start - 1].is_ascii_whitespace() {
            start -= 1;
        }
        b.replace_range(start..end, "");
        from = start;
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY: &str = "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  <rdf:Description rdf:about=\"\"\n    xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n   xmp:Rating=\"3\">\n  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>\n";

    const LIGHTROOM: &str = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  <rdf:Description rdf:about=\"\"\n    xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\"\n   crs:Exposure2012=\"+0.70\"\n   crs:HasSettings=\"True\">\n   <crs:ToneCurvePV2012>\n    <rdf:Seq>\n     <rdf:li>0, 0</rdf:li>\n     <rdf:li>255, 255</rdf:li>\n    </rdf:Seq>\n   </crs:ToneCurvePV2012>\n  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n";

    fn sample() -> Crs {
        Crs {
            attrs: vec![("Version".into(), "15.0".into()), ("Exposure2012".into(), "+0.50".into()), ("HasSettings".into(), "True".into())],
            seqs: vec![("ToneCurvePV2012".into(), vec!["0, 0".into(), "64, 43".into(), "255, 255".into()])],
            orientation: None,
        }
    }

    #[test]
    fn written_replaced_and_removed() {
        let a = apply(EMPTY, Some(&sample())).unwrap();
        assert!(a.contains("crs:Exposure2012=\"+0.50\"") && a.contains("<rdf:li>64, 43</rdf:li>") && a.contains("xmlns:crs=") && a.contains(&format!("{MARKER}=\"1\"")), "{a}");
        assert!(a.contains("xmp:Rating=\"3\""), "other fields stay");
        assert!(!has_foreign(&a));
        // ours is replaced, not doubled
        let mut c = sample();
        c.attrs[1].1 = "-1.00".into();
        c.seqs.clear();
        let b = apply(&a, Some(&c)).unwrap();
        assert!(b.contains("crs:Exposure2012=\"-1.00\"") && !b.contains("+0.50") && !b.contains("ToneCurvePV2012"), "{b}");
        assert_eq!(b.matches(MARKER).count(), 1);
        // removed again: no crs field and no marker left
        let e = apply(&b, None).unwrap();
        assert!(!has_crs(&e) && !e.contains(MARKER) && e.contains("xmp:Rating=\"3\""), "{e}");
        assert!(crate::xmp::readable(&e));
    }

    #[test]
    fn foreign_values_stay() {
        assert!(has_foreign(LIGHTROOM));
        assert_eq!(apply(LIGHTROOM, Some(&sample())).unwrap(), LIGHTROOM);
        assert_eq!(apply(LIGHTROOM, None).unwrap(), LIGHTROOM);
        // only a namespace declaration is no foreign value
        assert!(!has_foreign("<rdf:Description xmlns:crs=\"x\"/>"));
    }

    #[test]
    fn nothing_to_remove_keeps_the_text() {
        assert_eq!(apply(EMPTY, None).unwrap(), EMPTY);
    }

    #[test]
    fn orientation_only_ours() {
        let c = Crs { orientation: Some(6), ..sample() };
        let a = apply(EMPTY, Some(&c)).unwrap();
        assert!(a.contains("tiff:Orientation=\"6\"") && a.contains(ORIENTATION_MARKER), "{a}");
        let b = apply(&a, Some(&sample())).unwrap();
        assert!(!b.contains("tiff:Orientation") && !b.contains(ORIENTATION_MARKER), "{b}");
        // a foreign orientation stays and ours is not added
        let foreign = EMPTY.replace("xmp:Rating=\"3\"", "xmp:Rating=\"3\"\n   tiff:Orientation=\"8\"");
        let f = apply(&foreign, Some(&c)).unwrap();
        assert!(f.contains("tiff:Orientation=\"8\"") && !f.contains("tiff:Orientation=\"6\""), "{f}");
        let g = apply(&f, None).unwrap();
        assert!(g.contains("tiff:Orientation=\"8\""), "{g}");
    }
}
