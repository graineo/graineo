//! A small, tolerant XMP reader for foreign sidecars and embedded packets.
//!
//! Reads the top-level properties of every `rdf:Description` in both RDF forms: as attributes
//! (`xmp:Rating="4"`) and as elements (`<xmp:Rating>4</xmp:Rating>`), including arrays (`rdf:Bag`/`rdf:Seq`/`rdf:Alt`,
//! `x-default` first). Properties are keyed by namespace URI, so prefixes do not matter. Nested structures are not
//! read. No DTDs and no entity expansion (roxmltree default).

use std::collections::HashMap;

pub const NS_RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
pub const NS_XMP: &str = "http://ns.adobe.com/xap/1.0/";
pub const NS_DC: &str = "http://purl.org/dc/elements/1.1/";
pub const NS_LR: &str = "http://ns.adobe.com/lightroom/1.0/";
pub const NS_PHOTOSHOP: &str = "http://ns.adobe.com/photoshop/1.0/";
pub const NS_EXIF: &str = "http://ns.adobe.com/exif/1.0/";
pub const NS_TIFF: &str = "http://ns.adobe.com/tiff/1.0/";
pub const NS_NIKON_NINE: &str = "http://ns.nikon.com/nine/1.0/";
pub const NS_NIKON_AST: &str = "http://ns.nikon.com/asteroid/1.0/";
pub const NS_NIKON_SDC: &str = "http://ns.nikon.com/sdc/1.0/";

/// Packets larger than this are refused (sidecars are a few KB; embedded XMP rarely above 100 KB).
pub const MAX_PACKET: usize = 16 * 1024 * 1024;

/// Value of one property.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XmpValue {
    Text(String),
    List(Vec<String>),
}

impl XmpValue {
    /// The text, or the first list item.
    pub fn first(&self) -> Option<&str> {
        match self {
            XmpValue::Text(t) => Some(t.as_str()),
            XmpValue::List(l) => l.first().map(String::as_str),
        }
    }
    pub fn items(&self) -> Vec<&str> {
        match self {
            XmpValue::Text(t) => vec![t.as_str()],
            XmpValue::List(l) => l.iter().map(String::as_str).collect(),
        }
    }
}

/// The properties of a parsed packet, keyed by (namespace URI, local name). Also remembers every declared namespace.
#[derive(Debug, Clone, Default)]
pub struct XmpPacket {
    props: HashMap<(String, String), XmpValue>,
    namespaces: Vec<String>,
}

impl XmpPacket {
    /// Parses packet text. Leading/trailing bytes around the `x:xmpmeta` (or bare `rdf:RDF`) element are ignored, so
    /// whole files with `<?xpacket?>` wrappers or padding work too.
    pub fn parse(text: &str) -> Result<XmpPacket, String> {
        if text.len() > MAX_PACKET {
            return Err("packet too large".into());
        }
        let body = isolate(text).ok_or("no XMP packet found")?;
        let doc = roxmltree::Document::parse(body).map_err(|e| e.to_string())?;
        let mut packet = XmpPacket::default();
        for node in doc.descendants().filter(|n| n.is_element()) {
            for ns in node.namespaces() {
                if !packet.namespaces.iter().any(|n| n == ns.uri()) {
                    packet.namespaces.push(ns.uri().to_string());
                }
            }
            if node.tag_name().namespace() == Some(NS_RDF) && node.tag_name().name() == "Description" {
                packet.read_description(node);
            }
        }
        Ok(packet)
    }

    /// Finds and parses the packet in raw bytes (an image file region, a sidecar). UTF-8 only.
    pub fn from_bytes(bytes: &[u8]) -> Result<XmpPacket, String> {
        let start = find(bytes, b"<x:xmpmeta").or_else(|| find(bytes, b"<rdf:RDF")).ok_or("no XMP packet found")?;
        let tail = &bytes[start..];
        let end = find(tail, b"</x:xmpmeta>").map(|e| e + 12).or_else(|| find(tail, b"</rdf:RDF>").map(|e| e + 10)).ok_or("XMP packet is cut off")?;
        let text = std::str::from_utf8(&tail[..end]).map_err(|_| "XMP packet is not UTF-8")?;
        XmpPacket::parse(text)
    }

    fn read_description(&mut self, node: roxmltree::Node) {
        for a in node.attributes() {
            if let Some(ns) = a.namespace() {
                if ns != NS_RDF {
                    self.props.entry((ns.to_string(), a.name().to_string())).or_insert_with(|| XmpValue::Text(a.value().to_string()));
                }
            }
        }
        for child in node.children().filter(|c| c.is_element()) {
            let Some(ns) = child.tag_name().namespace() else { continue };
            if ns == NS_RDF {
                continue;
            }
            let key = (ns.to_string(), child.tag_name().name().to_string());
            if self.props.contains_key(&key) {
                continue;
            }
            let array = child.children().find(|c| c.is_element() && c.tag_name().namespace() == Some(NS_RDF) && matches!(c.tag_name().name(), "Bag" | "Seq" | "Alt"));
            let value = match array {
                Some(arr) => {
                    let mut items: Vec<(bool, String)> = arr
                        .children()
                        .filter(|li| li.is_element() && li.tag_name().name() == "li")
                        .map(|li| (li.attribute(("http://www.w3.org/XML/1998/namespace", "lang")) == Some("x-default"), text_of(li)))
                        .collect();
                    // Alt: x-default first
                    items.sort_by_key(|(default, _)| !*default);
                    XmpValue::List(items.into_iter().map(|(_, t)| t).collect())
                }
                None => {
                    if child.children().any(|c| c.is_element()) {
                        continue; // a structure: not needed
                    }
                    match child.attribute((NS_RDF, "resource")) {
                        Some(r) => XmpValue::Text(r.to_string()),
                        None => XmpValue::Text(text_of(child)),
                    }
                }
            };
            self.props.insert(key, value);
        }
    }

    pub fn get(&self, ns: &str, name: &str) -> Option<&XmpValue> {
        self.props.get(&(ns.to_string(), name.to_string()))
    }

    /// Trimmed, non-empty text of a property (first item of an array).
    pub fn text(&self, ns: &str, name: &str) -> Option<&str> {
        self.get(ns, name).and_then(XmpValue::first).map(str::trim).filter(|t| !t.is_empty())
    }

    pub fn list(&self, ns: &str, name: &str) -> Vec<String> {
        self.get(ns, name).map(|v| v.items().into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()).unwrap_or_default()
    }

    /// Integer value (also "4.0"); `None` if missing or not a number.
    pub fn int(&self, ns: &str, name: &str) -> Option<i64> {
        let t = self.text(ns, name)?;
        t.parse::<i64>().ok().or_else(|| t.parse::<f64>().ok().filter(|f| f.is_finite() && f.fract() == 0.0 && f.abs() < 1e12).map(|f| f as i64))
    }

    /// Whether the packet declares the namespace (used to recognize the writer).
    pub fn declares(&self, ns: &str) -> bool {
        self.namespaces.iter().any(|n| n == ns)
    }
}

fn text_of(node: roxmltree::Node) -> String {
    node.descendants().filter(|n| n.is_text()).filter_map(|n| n.text()).collect::<String>()
}

fn isolate(text: &str) -> Option<&str> {
    let start = text.find("<x:xmpmeta").or_else(|| text.find("<rdf:RDF"))?;
    let tail = &text[start..];
    let end = tail.rfind("</x:xmpmeta>").map(|e| e + 12).or_else(|| tail.rfind("</rdf:RDF>").map(|e| e + 10))?;
    Some(&tail[..end])
}

pub(crate) fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ATTR: &str = r#"<?xpacket begin="" id="x"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmp:Rating="4" xmp:Label="Orange">
<dc:subject><rdf:Bag><rdf:li>A</rdf:li><rdf:li> B </rdf:li></rdf:Bag></dc:subject>
<dc:title><rdf:Alt><rdf:li xml:lang="de">Titel</rdf:li><rdf:li xml:lang="x-default">Title</rdf:li></rdf:Alt></dc:title>
</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#;

    #[test]
    fn attribute_and_element_form() {
        let p = XmpPacket::parse(ATTR).unwrap();
        assert_eq!(p.int(NS_XMP, "Rating"), Some(4));
        assert_eq!(p.text(NS_XMP, "Label"), Some("Orange"));
        assert_eq!(p.list(NS_DC, "subject"), ["A", "B"]);
        assert_eq!(p.text(NS_DC, "title"), Some("Title"));
        let elem = ATTR.replace(r#" xmp:Rating="4" xmp:Label="Orange">"#, "><xmp:Rating>2.0</xmp:Rating><xmp:Label>Rosa</xmp:Label>");
        let p = XmpPacket::parse(&elem).unwrap();
        assert_eq!(p.int(NS_XMP, "Rating"), Some(2));
        assert_eq!(p.text(NS_XMP, "Label"), Some("Rosa"));
    }

    #[test]
    fn other_prefixes_and_garbage() {
        let p = XmpPacket::from_bytes(b"\0\0junk<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description xmlns:q=\"http://ns.adobe.com/xap/1.0/\" q:Rating=\"5\"/></rdf:RDF>\xff\xff").unwrap();
        assert_eq!(p.int(NS_XMP, "Rating"), Some(5));
        for bad in ["", "<x:xmpmeta", "<x:xmpmeta></x:xmpmeta>", "<rdf:RDF><a></rdf:RDF>"] {
            let _ = XmpPacket::parse(bad); // must not panic
        }
        assert!(XmpPacket::parse("<!DOCTYPE x [<!ENTITY a \"b\">]><x:xmpmeta xmlns:x=\"adobe:ns:meta/\">&a;</x:xmpmeta>").is_err());
    }
}
