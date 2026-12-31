//! What graineo writes into the metadata of a JPEG file (option "Metadaten in JPEG-Dateien schreiben") and how it is put
//! into the packets that are already there. Pure: library values and the old packets in, new packets out; the bytes of
//! the file are [`photo_meta::jpeg_embed`]'s, the safe replacing of the file is [`crate::embed_writer`]'s.
//!
//! **What**: stars, colour label, keywords (flat and hierarchical), and the texts set in graineo that have an XMP property
//! and/or an IPTC-IIM dataset (title, description, headline, creator, rights, credit, source, instructions, genre, job,
//! places …). **Not**: the pick/reject mark, the people, the contact block of the creator (a nested structure),
//! the develop settings, virtual copies. Marked keywords: [`WRITE_NOT_EXPORTED_KEYWORDS`].
//!
//! **Merging, never replacing**: only the properties named in [`MANAGED`] are set or removed; every other property of the
//! packet stays character for character (checked after the edit). A packet spread over several `rdf:Description` (as
//! exiftool writes them) is joined into one first ([`joined`]). Refused ([`Reason`]): descriptions that cannot be joined
//! without a doubt, a namespace prefix bound to another URI, text that is not well-formed XML.
//! **Never overwrite what the library never changed, never remove what graineo did not write**: a rating or label the
//! library never set (`rating_time` empty and no stars) is left as it is in the file; a label text that no colour of
//! graineo stands for stays when the rating changes; keywords of the file that graineo never wrote (`graineo:Keywords`
//! lists what it did) stay next to ours, in `dc:subject`, `lr:hierarchicalSubject` and the IPTC keywords alike; of a
//! language alternative (`dc:title`, `dc:description`, `dc:rights`) only the `x-default` entry is replaced, and only when
//! the text changed; a creator list of several entries is replaced only when the creator was changed; IPTC datasets of
//! others are passed through byte for byte (never recoded), their digest in the XMP follows the block.

use std::collections::BTreeMap;

use photo_meta::jpeg_embed::Dataset;

use crate::db::Db;
use crate::meta_fields::{FieldId, FIELDS};

type R<T> = Result<T, Reason>;

/// Why a file is not written: one word (German translation key) for the list of the activity panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reason(pub &'static str);

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

const XMP_BAD: Reason = Reason("ungewöhnlich");

/// Are keywords marked "never export" written into the file as well? No: the wish behind
/// the option is that other programs see what graineo shows, but the mark is a wish that people do not see a keyword.
/// Turning it over is this one value.
pub const WRITE_NOT_EXPORTED_KEYWORDS: bool = false;

/// Longest text written (characters), as in the export.
const MAX_TEXT: usize = photo_meta::meta_writer::MAX_TEXT_CHARS;
const MAX_KEYWORDS: usize = photo_meta::meta_writer::MAX_KEYWORDS;

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
/// (prefix, URI) of the namespaces of the managed properties.
const NAMESPACES: [(&str, &str); 7] = [
    ("xmp", "http://ns.adobe.com/xap/1.0/"),
    ("dc", "http://purl.org/dc/elements/1.1/"),
    ("lr", "http://ns.adobe.com/lightroom/1.0/"),
    ("photoshop", "http://ns.adobe.com/photoshop/1.0/"),
    ("Iptc4xmpCore", "http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/"),
    ("xmpRights", "http://ns.adobe.com/xap/1.0/rights/"),
    (crate::XMP_PREFIX, crate::XMP_NS),
];

fn ns_of(prefix: &str) -> &'static str {
    NAMESPACES.iter().find(|(p, _)| *p == prefix).map(|(_, u)| *u).unwrap_or("")
}

/// The properties graineo may set or remove in the embedded XMP; anything else is the file's.
pub const MANAGED: &[&str] = &[
    "xmp:Rating",
    "xmp:Label",
    "xmp:MetadataDate",
    "dc:subject",
    "lr:hierarchicalSubject",
    "dc:title",
    "dc:description",
    "dc:creator",
    "dc:rights",
    "xmpRights:UsageTerms",
    "photoshop:Headline",
    "photoshop:CaptionWriter",
    "photoshop:AuthorsPosition",
    "photoshop:Credit",
    "photoshop:Source",
    "photoshop:Instructions",
    "photoshop:TransmissionReference",
    "photoshop:City",
    "photoshop:State",
    "photoshop:Country",
    "Iptc4xmpCore:IntellectualGenre",
    "Iptc4xmpCore:Location",
    "Iptc4xmpCore:CountryCode",
    // the digest of the IPTC block that the XMP was last in step with: follows the block when it is changed here
    "photoshop:LegacyIPTCDigest",
    "graineo:RatingTime",
    "graineo:KeywordsTime",
    // the keywords graineo wrote (leaves and paths): the only ones it may take out of the file again
    "graineo:Keywords",
    // the texts graineo wrote into the file (XMP names, comma separated): a text taken away in graineo is taken out again
    "graineo:Fields",
    // the texts the user emptied (`crate::xmp::CLEARED`): EXIF, which is never written, may still hold one
    crate::xmp::CLEARED,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Simple,
    Alt,
    Seq,
    Bag,
}

fn shape_of(key: &str) -> Shape {
    match key {
        "dc:title" | "dc:description" | "dc:rights" | "xmpRights:UsageTerms" => Shape::Alt,
        "dc:creator" => Shape::Seq,
        "dc:subject" | "lr:hierarchicalSubject" | "graineo:Keywords" => Shape::Bag,
        _ => Shape::Simple,
    }
}

/// One property to set (`Some`) or remove (`None`; of a language alternative only the `x-default` entry). `Some` of an
/// empty list: the whole property goes, every language of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Prop {
    pub key: &'static str,
    pub values: Option<Vec<String>>,
}

/// What the library says about a file, as far as it goes into the packets.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wish {
    /// the stars (`None`: the library never set a rating, the file's stays)
    pub stars: Option<u8>,
    /// the text of the label; `Some("")`: remove a label of ours; `None`: leave
    pub label: Option<String>,
    /// keywords: leaves for `dc:subject` (the IIM keywords), paths for `lr:hierarchicalSubject`; `Some` of two empty
    /// lists removes ours; `None`: leave
    pub keywords: Option<(Vec<String>, Vec<String>)>,
    /// the library never changed its keywords: keywords of the file it does not have are not dropped
    pub keywords_never_set: bool,
    /// texts set in graineo: (XMP property, IIM dataset, value)
    pub texts: Vec<(&'static str, Option<u8>, String)>,
    pub rating_time: Option<i64>,
    pub keyword_time: Option<i64>,
    /// texts the user emptied (XMP property, IIM dataset): taken out of the file, whoever wrote them, and named in the
    /// packet ([`crate::xmp::CLEARED`])
    pub cleared: Vec<(&'static str, Option<u8>)>,
    /// texts without an own value (XMP property, IIM dataset, the file's value as the library read it): put back when
    /// the packet still marks them as emptied (⌘Z after the file was written)
    pub unset: Vec<(&'static str, Option<u8>, String)>,
    /// IPTC datasets of texts graineo wrote earlier and the library no longer has: taken out of the file (set by [`plan`])
    pub removed_iim: Vec<u8>,
    /// IPTC keywords of the file that graineo did not write: stay, byte for byte (set by [`plan`])
    pub iim_keep: Vec<Vec<u8>>,
}

fn clip(s: &str, chars: usize) -> String {
    s.trim().chars().take(chars).collect()
}

/// What the library holds of `file` for the packets. `Ok(None)`: not in the library.
pub fn wish(db: &Db, file: i64) -> Result<Option<Wish>, String> {
    let Some((holder, w)) = crate::sync::db_values(db, file)? else { return Ok(None) };
    let mut out = Wish { rating_time: w.rating_time, keyword_time: w.keyword_time, ..Default::default() };
    // a rejection is not written; the stars are. Only marks the library has a time for (set in graineo or taken from a
    // catalog): stars it only read from the file once are the file's, and a later change by another program is not undone
    out.label = None;
    if w.rating_time.is_some() {
        out.stars = Some(w.stars);
        out.label = Some(if w.label > 0 { crate::label_names::active().xmp_text(w.label).to_string() } else { String::new() });
    }
    let (subject, paths) = crate::keywords::export_lists_with(&db.conn, holder, true, !WRITE_NOT_EXPORTED_KEYWORDS)?;
    out.keywords_never_set = w.keyword_time.is_none();
    if !subject.is_empty() {
        out.keywords = Some((subject.into_iter().take(MAX_KEYWORDS).collect(), paths.into_iter().take(MAX_KEYWORDS).collect()));
    } else if w.keyword_time.is_some() {
        out.keywords = Some((Vec::new(), Vec::new()));
    }
    // the contact block is a structure inside the packet: not written
    let written = |name: &str| !name.starts_with("Iptc4xmpCore:Ci") && MANAGED.contains(&name);
    let four = [(FieldId::Title, w.title), (FieldId::Description, w.description), (FieldId::Creator, w.creator), (FieldId::Copyright, w.copyright)];
    let four = four.into_iter().filter_map(|(id, v)| Some((crate::text_fields::xmp_name(id), v?)));
    for (name, v) in four.chain(w.extra_texts).filter(|(n, _)| written(n)) {
        let v = clip(&v, MAX_TEXT);
        if v.is_empty() {
            out.cleared.push((name, iim_of(name)));
        } else {
            out.texts.push((name, iim_of(name), v));
        }
    }
    out.unset = w.unset_texts.into_iter().filter(|(n, _)| written(n)).filter_map(|(n, v)| Some((n, iim_of(n), clip(&v?, MAX_TEXT)))).collect();
    Ok(Some(out))
}

/// The IPTC dataset beside an XMP property.
fn iim_of(name: &str) -> Option<u8> {
    FIELDS.iter().find(|d| d.xmp.first() == Some(&name)).and_then(|d| d.iim)
}

impl Wish {
    /// The XMP properties of the wish.
    fn props(&self) -> Vec<Prop> {
        let mut v = Vec::new();
        let set = |key: &'static str, values: Vec<String>| Prop { key, values: Some(values) };
        if let Some(s) = self.stars {
            v.push(set("xmp:Rating", vec![s.min(5).to_string()]));
        }
        match self.label.as_deref() {
            Some("") => v.push(Prop { key: "xmp:Label", values: None }),
            Some(t) => v.push(set("xmp:Label", vec![t.to_string()])),
            None => {}
        }
        if let Some((subject, paths)) = &self.keywords {
            for (key, list) in [("dc:subject", subject), ("lr:hierarchicalSubject", paths)] {
                v.push(if list.is_empty() { Prop { key, values: None } } else { set(key, list.clone()) });
            }
        }
        for (key, _, text) in &self.texts {
            v.push(set(key, vec![text.clone()]));
        }
        if !self.texts.is_empty() {
            v.push(set("graineo:Fields", vec![self.texts.iter().map(|t| t.0).collect::<Vec<_>>().join(",")]));
        }
        for (key, _) in &self.cleared {
            v.push(set(key, Vec::new()));
        }
        if !self.cleared.is_empty() {
            v.push(set(crate::xmp::CLEARED, vec![self.cleared.iter().map(|t| t.0).collect::<Vec<_>>().join(",")]));
        }
        if let Some(t) = self.rating_time {
            v.push(set("graineo:RatingTime", vec![t.to_string()]));
        }
        if let Some(t) = self.keyword_time {
            v.push(set("graineo:KeywordsTime", vec![t.to_string()]));
        }
        v
    }
}

// ───────────────────────────────────────────────────────────────────────── XMP

fn text_of(n: roxmltree::Node) -> String {
    n.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect()
}

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// The `rdf:Alt` list inside a property element.
fn alt_of<'a, 'b>(e: roxmltree::Node<'a, 'b>) -> Option<roxmltree::Node<'a, 'b>> {
    e.children().find(|c| c.is_element() && c.tag_name().namespace() == Some(RDF) && c.tag_name().name() == "Alt")
}

/// The `x-default` entry of a language alternative.
fn default_entry<'a, 'b>(e: roxmltree::Node<'a, 'b>) -> Option<roxmltree::Node<'a, 'b>> {
    alt_of(e)?.children().find(|l| l.is_element() && l.tag_name().namespace() == Some(RDF) && l.tag_name().name() == "li" && l.attributes().any(|a| a.namespace() == Some(XML_NS) && a.name() == "lang" && a.value() == "x-default"))
}

/// The value of every managed property of the description: an attribute, or an element (the entries of a list joined by
/// `\u{1}`). The one view that "what was written" and "what was there" are compared in.
fn props_of(desc: roxmltree::Node) -> BTreeMap<&'static str, String> {
    let mut out = BTreeMap::new();
    for key in MANAGED {
        let (p, local) = key.split_once(':').unwrap_or(("", key));
        let uri = ns_of(p);
        if let Some(a) = desc.attributes().find(|a| a.namespace() == Some(uri) && a.name() == local) {
            out.insert(*key, a.value().to_string());
        } else if let Some(e) = desc.children().find(|c| c.is_element() && c.tag_name().namespace() == Some(uri) && c.tag_name().name() == local) {
            if shape_of(key) == Shape::Alt {
                // a language alternative counts with its default entry (the other languages are not ours)
                if let Some(t) = default_entry(e).map(text_of) {
                    out.insert(*key, t);
                }
                continue;
            }
            let li: Vec<String> = e
                .descendants()
                .filter(|d| d.is_element() && d.tag_name().namespace() == Some(RDF) && d.tag_name().name() == "li")
                .map(text_of)
                .collect();
            out.insert(*key, if li.is_empty() { text_of(e) } else { li.join("\u{1}") });
        }
    }
    out
}

fn one_description<'a, 'b>(doc: &'a roxmltree::Document<'b>) -> R<roxmltree::Node<'a, 'b>> {
    let root = doc.root_element();
    let is = |n: roxmltree::Node, name: &str, ns: &str| n.is_element() && n.tag_name().name() == name && n.tag_name().namespace() == Some(ns);
    let rdf = if is(root, "RDF", RDF) {
        root
    } else if is(root, "xmpmeta", "adobe:ns:meta/") {
        let mut rdfs = root.children().filter(|c| c.is_element());
        let r = rdfs.next().filter(|r| is(*r, "RDF", RDF)).ok_or(XMP_BAD)?;
        if rdfs.next().is_some() {
            return Err(XMP_BAD);
        }
        r
    } else {
        return Err(XMP_BAD);
    };
    let mut kids = rdf.children().filter(|c| c.is_element());
    let d = kids.next().filter(|d| is(*d, "Description", RDF)).ok_or(XMP_BAD)?;
    if kids.next().is_some() {
        return Err(XMP_BAD);
    }
    Ok(d)
}

/// The packet with its description in one block: several top-level descriptions of the same thing are joined
/// ([`crate::xmp::joined_blocks`]), one stays as it is. Refused whenever the joined packet does not hold exactly what
/// the blocks held: a property that stands in two blocks, blocks about different things, attributes that change the
/// meaning of a whole block (`xml:lang`, `rdf:ID` …), a prefix or default namespace that would come to mean another.
fn joined(packet: &str) -> R<std::borrow::Cow<'_, str>> {
    let bom = if packet.starts_with('\u{feff}') { '\u{feff}'.len_utf8() } else { 0 };
    let text = &packet[bom..];
    let doc = roxmltree::Document::parse(text).map_err(|_| XMP_BAD)?;
    if one_description(&doc).is_ok() {
        return Ok(packet.into());
    }
    let new = crate::xmp::joined_blocks(text).ok_or(XMP_BAD)?;
    let new_doc = roxmltree::Document::parse(&new).map_err(|_| XMP_BAD)?;
    one_description(&new_doc)?;
    let held = held_by_blocks(text, &doc).ok_or(XMP_BAD)?;
    if held_by_blocks(&new, &new_doc).as_ref() != Some(&held) {
        return Err(XMP_BAD);
    }
    Ok(format!("{}{new}", &packet[..bom]).into())
}

/// Everything a packet holds, however its properties are spread over the top-level descriptions: their attributes, their
/// elements (character for character, and with the namespaces the names stand for), every comment and processing
/// instruction, and what stands before the first block. `None`: something only a block of its own can say.
fn held_by_blocks(text: &str, doc: &roxmltree::Document) -> Option<Vec<String>> {
    let rdf = doc.descendants().find(|n| n.has_tag_name((RDF, "RDF")))?;
    let blocks: Vec<_> = rdf.children().filter(|n| n.is_element()).collect();
    let mut held = vec![format!("before {}", &text[..blocks.first()?.range().start])];
    for b in &blocks {
        for a in b.attributes() {
            match a.namespace() {
                Some(RDF) if a.name() == "about" => {}
                None | Some(RDF) | Some(XML_NS) => return None,
                Some(ns) => held.push(format!("attribute {ns} {} {}", a.name(), a.value())),
            }
        }
        for c in b.children() {
            if c.is_element() {
                let names: Vec<String> = c.descendants().filter(|n| n.is_element()).map(|n| format!("{:?} {:?}", n.tag_name(), n.attributes().map(|a| (a.namespace(), a.name())).collect::<Vec<_>>())).collect();
                held.push(format!("element {} {}", &text[c.range()], names.join(" ")));
            } else if c.is_text() && c.text().is_some_and(|t| !t.trim().is_empty()) {
                return None;
            }
        }
    }
    held.extend(doc.descendants().filter(|n| n.is_comment() || n.is_pi()).map(|n| format!("note {}", &text[n.range()])));
    held.sort();
    Some(held)
}

/// Index of the `>` that ends the start tag at `start` (quotes respected).
fn tag_end(t: &str, start: usize) -> Option<usize> {
    let mut q = None;
    for (i, c) in t[start..].char_indices() {
        match (q, c) {
            (None, '"' | '\'') => q = Some(c),
            (Some(x), c) if c == x => q = None,
            (None, '>') => return Some(start + i),
            _ => {}
        }
    }
    None
}

fn with_leading_space(t: &str, from: usize) -> usize {
    let mut s = from;
    while s > 0 && t.as_bytes()[s - 1].is_ascii_whitespace() {
        s -= 1;
    }
    s
}

fn esc_attr(s: &str) -> String {
    photo_meta::xml_text::escape_attr(s)
}

/// The packet with the properties set or removed. `old`: the packet of the file (`None`: a new one).
pub fn merge_xmp(old: Option<&str>, props: &[Prop]) -> R<String> {
    let fresh;
    let base = match old {
        Some(t) => t,
        None => {
            fresh = crate::xmp::new_file();
            &fresh
        }
    };
    let base = &*joined(base)?;
    let bom = if base.starts_with('\u{feff}') { '\u{feff}'.len_utf8() } else { 0 };
    let text = &base[bom..];
    let doc = roxmltree::Document::parse(text).map_err(|_| XMP_BAD)?;
    let desc = one_description(&doc)?;
    let r = desc.range();
    let open_end = tag_end(text, r.start).ok_or(XMP_BAD)?;
    let self_closing = text[..open_end].ends_with('/');
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    // a language alternative that is there is edited inside (its `x-default` entry), the other languages stay
    let mut inline: Vec<&str> = Vec::new();
    for p in props.iter().filter(|p| shape_of(p.key) == Shape::Alt && p.values.as_ref().is_none_or(|v| v.len() == 1)) {
        let (pre, local) = p.key.split_once(':').unwrap_or(("", p.key));
        let Some(e) = desc.children().find(|c| c.is_element() && c.tag_name().namespace() == Some(ns_of(pre)) && c.tag_name().name() == local) else { continue };
        let Some(alt) = alt_of(e) else { continue };
        let alt_open = tag_end(text, alt.range().start).ok_or(XMP_BAD)?;
        if text[..alt_open].ends_with('/') {
            continue;
        }
        let qname_of = |n: roxmltree::Node| -> &str {
            let r = n.range();
            let end = text[r.start + 1..].find(|c: char| c.is_whitespace() || c == '>' || c == '/').map_or(r.end, |i| r.start + 1 + i);
            &text[r.start + 1..end]
        };
        let li_name = format!("{}:li", qname_of(alt).split_once(':').map_or("", |(pre, _)| pre)).trim_start_matches(':').to_string();
        let li_name = if li_name.is_empty() { "li".to_string() } else { li_name };
        let entry = default_entry(e);
        match (&p.values, entry) {
            (Some(v), Some(l)) => edits.push((l.range().start, l.range().end, format!("<{li_name} xml:lang=\"x-default\">{}</{li_name}>", photo_meta::xml_text::escape_text(&v[0])))),
            (Some(v), None) => edits.push((alt_open + 1, alt_open + 1, format!("<{li_name} xml:lang=\"x-default\">{}</{li_name}>", photo_meta::xml_text::escape_text(&v[0])))),
            (None, Some(l)) => {
                let others = alt.children().filter(|c| c.is_element() && c.id() != l.id()).count();
                let rg = if others > 0 { l.range() } else { e.range() };
                edits.push((with_leading_space(text, rg.start), rg.end, String::new()));
            }
            (None, None) => {}
        }
        inline.push(p.key);
    }
    let names: Vec<(&str, &str)> = props.iter().filter(|p| !inline.contains(&p.key)).map(|p| p.key.split_once(':').unwrap_or(("", p.key))).collect();
    let is_ours = |ns: Option<&str>, local: &str| names.iter().any(|(p, l)| *l == local && ns == Some(ns_of(p)));
    for a in desc.attributes() {
        if is_ours(a.namespace(), a.name()) {
            let rg = a.range();
            edits.push((with_leading_space(text, rg.start), rg.end, String::new()));
        }
    }
    for c in desc.children().filter(|c| c.is_element()) {
        if is_ours(c.tag_name().namespace(), c.tag_name().name()) {
            let rg = c.range();
            edits.push((with_leading_space(text, rg.start), rg.end, String::new()));
        }
    }
    // prefixes: the ones in scope, else our own where the prefix is free
    let mut declare = String::new();
    let mut prefix_of = |p: &str| -> R<String> {
        let uri = ns_of(p);
        if let Some(found) = desc.lookup_prefix(uri).filter(|f| !f.is_empty()) {
            return Ok(found.to_string());
        }
        match desc.lookup_namespace_uri(Some(p)) {
            None => {
                if !declare.contains(&format!(" xmlns:{p}=")) {
                    declare.push_str(&format!(" xmlns:{p}=\"{uri}\""));
                }
                Ok(p.to_string())
            }
            Some(u) if u == uri => Ok(p.to_string()),
            Some(_) => Err(XMP_BAD),
        }
    };
    let rdf = if props.iter().any(|p| p.values.as_ref().is_some_and(|v| !v.is_empty() && shape_of(p.key) != Shape::Simple)) {
        desc.lookup_prefix(RDF).filter(|f| !f.is_empty()).ok_or(XMP_BAD)?.to_string()
    } else {
        String::new()
    };
    let (mut attrs, mut elems) = (String::new(), String::new());
    for p in props.iter().filter(|p| !inline.contains(&p.key)) {
        let Some(values) = p.values.as_ref().filter(|v| !v.is_empty()) else { continue };
        let (pre, local) = p.key.split_once(':').unwrap_or(("", p.key));
        let name = format!("{}:{local}", prefix_of(pre)?);
        match shape_of(p.key) {
            Shape::Simple if values.len() == 1 && !values[0].contains(['\n', '\r', '\t']) => attrs.push_str(&format!(" {name}=\"{}\"", esc_attr(&values[0]))),
            Shape::Simple => elems.push_str(&format!("<{name}>{}</{name}>", photo_meta::xml_text::escape_text(&values.join("\n")))),
            shape => {
                let list = match shape {
                    Shape::Alt => "Alt",
                    Shape::Seq => "Seq",
                    _ => "Bag",
                };
                let lang = if shape == Shape::Alt { " xml:lang=\"x-default\"" } else { "" };
                elems.push_str(&format!("<{name}><{rdf}:{list}>"));
                for v in values {
                    elems.push_str(&format!("<{rdf}:li{lang}>{}</{rdf}:li>", photo_meta::xml_text::escape_text(v)));
                }
                elems.push_str(&format!("</{rdf}:{list}></{name}>"));
            }
        }
    }
    let qname_end = text[r.start + 1..].find(|c: char| c.is_whitespace() || c == '>' || c == '/').map_or(open_end, |i| r.start + 1 + i);
    let qname = &text[r.start + 1..qname_end];
    if self_closing {
        edits.push((open_end - 1, open_end + 1, format!("{declare}{attrs}>{elems}</{qname}>")));
    } else {
        edits.push((open_end, open_end, format!("{declare}{attrs}")));
        let close = text[..r.end].rfind("</").ok_or(XMP_BAD)?;
        edits.push((close, close, elems));
    }
    edits.sort_by(|a, b| (b.0, b.1).cmp(&(a.0, a.1)));
    let mut out = text.to_string();
    let mut limit = usize::MAX;
    for (s, e, r) in edits {
        // two edits never overlap: removed pieces are distinct nodes, insertions sit at tag ends
        if e > limit {
            return Err(XMP_BAD);
        }
        out.replace_range(s..e, &r);
        limit = s;
    }
    // the padding of the old packet goes; a packet without wrapper stays without
    if let Some(i) = out.rfind("<?xpacket end") {
        let s = with_leading_space(&out, i);
        out.replace_range(s..i, "\n");
    }
    let out = format!("{}{out}", &base[..bom]);
    if out.len() > photo_meta::jpeg_embed::MAX_XMP {
        return Err(Reason("zu viele Metadaten"));
    }
    verify_merge(text, &doc, desc, &out, props)?;
    Ok(out)
}

/// The edit did what it should and nothing else: the packet parses, has one description, every other attribute and
/// element of the description is there as it was, and the managed properties are what was asked.
fn verify_merge(old_text: &str, old_doc: &roxmltree::Document, old_desc: roxmltree::Node, new_full: &str, props: &[Prop]) -> R<()> {
    let bom = if new_full.starts_with('\u{feff}') { '\u{feff}'.len_utf8() } else { 0 };
    let new_text = &new_full[bom..];
    let doc = roxmltree::Document::parse(new_text).map_err(|_| Reason("Prüfung"))?;
    let desc = one_description(&doc).map_err(|_| Reason("Prüfung"))?;
    let touched = |ns: Option<&str>, local: &str| props.iter().any(|p| p.key.split_once(':').is_some_and(|(pre, l)| l == local && ns == Some(ns_of(pre))));
    let others = |text: &str, d: roxmltree::Node| -> (Vec<(String, String)>, Vec<String>) {
        let mut a: Vec<(String, String)> = d.attributes().filter(|a| !touched(a.namespace(), a.name())).map(|a| (format!("{:?}{}", a.namespace(), a.name()), a.value().to_string())).collect();
        a.sort();
        let mut e: Vec<String> = d.children().filter(|c| c.is_element() && !touched(c.tag_name().namespace(), c.tag_name().name())).map(|c| text[c.range()].to_string()).collect();
        e.sort();
        (a, e)
    };
    let (mut want_attrs, want_elems) = others(old_text, old_desc);
    let (got_attrs, got_elems) = others(new_text, desc);
    // namespace declarations are not attributes; nothing else may differ
    want_attrs.sort();
    if want_attrs != got_attrs || want_elems != got_elems {
        return Err(Reason("Prüfung"));
    }
    let mut expect = props_of(old_desc);
    for p in props {
        match &p.values {
            Some(v) if !v.is_empty() => {
                expect.insert(MANAGED.iter().find(|k| **k == p.key).copied().ok_or(Reason("Prüfung"))?, v.join(if shape_of(p.key) == Shape::Simple { "\n" } else { "\u{1}" }));
            }
            _ => {
                expect.remove(p.key);
            }
        }
    }
    // an element that holds several lines is read back with them; compare through the same view
    let got = props_of(desc);
    if expect != got {
        return Err(Reason("Prüfung"));
    }
    // the rest of the packet around the description is untouched
    let (a, b) = (old_desc.range(), desc.range());
    let squeeze = |t: &str| t.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    if old_text[..a.start] != new_text[..b.start] || squeeze(&old_text[a.end..]) != squeeze(&new_text[b.end..]) {
        // the closing tag of a description that was `<rdf:Description .../>` moves, the rest must not
        return Err(Reason("Prüfung"));
    }
    let _ = old_doc;
    Ok(())
}

// ───────────────────────────────────────────────────────────────────────── IPTC-IIM

/// Longest value of a dataset in bytes (IPTC-IIM standard).
fn iim_limit(ds: u8) -> usize {
    match ds {
        5 => 64,
        25 => 64,
        4 => 68,
        40 => 256,
        80 | 85 | 90 | 92 | 95 | 103 | 110 | 115 | 122 => 32,
        100 => 3,
        101 => 64,
        105 => 256,
        116 => 128,
        120 => 2000,
        _ => 64,
    }
}

const UTF8_ESC: [u8; 3] = [0x1B, 0x25, 0x47];
const LATIN1_ESC: [u8; 3] = [0x1B, 0x2D, 0x41];

/// Datasets of record 2 that are no text (object preview and its metadata): never looked into.
fn iim_is_binary(d: &Dataset) -> bool {
    d.0 == 2 && (200..=202).contains(&d.1)
}

/// The datasets of the file with the wish put in: the datasets of ours replaced, **every other dataset of the file
/// passed through byte for byte** (never recoded: undeclared Windows-1252 or Mac text stays what it is, binary datasets
/// are not looked into). Ours are written in the character set the file has: UTF-8 when it says so or says nothing and
/// all its other text is valid UTF-8 (then declared); Latin-1 when it declares that; ASCII only for any other or an
/// undeclared set of unknown kind ([`Reason`] "Zeichensatz" when ours do not fit). Empty: nothing to write.
pub fn merge_iim(old: Option<&[Dataset]>, wish: &Wish) -> R<Vec<Dataset>> {
    let mut ours: Vec<u8> = Vec::new();
    let mut texts: Vec<(u8, String)> = Vec::new();
    for (_, ds, text) in &wish.texts {
        let Some(ds) = ds else { continue };
        ours.push(*ds);
        texts.push((*ds, clip_bytes_str(text, iim_limit(*ds))));
    }
    if let Some((subject, _)) = &wish.keywords {
        ours.push(25);
        for k in subject {
            texts.push((25, clip_bytes_str(k, iim_limit(25))));
        }
    }
    ours.extend(wish.removed_iim.iter().copied());
    if ours.is_empty() {
        return Ok(old.map(<[_]>::to_vec).unwrap_or_default());
    }
    let mut sets: Vec<Dataset> = old.map(<[_]>::to_vec).unwrap_or_default();
    let charset = sets.iter().find(|d| d.0 == 1 && d.1 == 90).map(|d| d.2.clone());
    // texts the file already says (as one dataset with the whole text or the text cut to the dataset's limit, or as
    // several datasets that read as the library's one text): their datasets stay byte for byte. A text longer than the
    // limit of its dataset that another program wrote whole, and several creators, are not cut down because some other
    // field of the photo changed
    let mut said: Vec<u8> = Vec::new();
    for (_, ds, text) in &wish.texts {
        let Some(ds) = ds else { continue };
        let there: Vec<String> = sets.iter().filter(|d| d.0 == 2 && d.1 == *ds).map(|d| iim_text(&d.2, charset.as_deref()).trim().to_string()).collect();
        let same = match there.as_slice() {
            [] => false,
            [one] => one == text.trim() || *one == clip_bytes_str(text, iim_limit(*ds)).trim(),
            many => many.join("; ") == text.trim(),
        };
        if same {
            said.push(*ds);
        }
    }
    let passed: Vec<Dataset> = sets.iter().filter(|d| d.0 == 2 && said.contains(&d.1)).cloned().collect();
    sets.retain(|d| !(d.0 == 2 && ours.contains(&d.1)));
    let kept_is_utf8 = sets.iter().filter(|d| d.0 == 2 && !iim_is_binary(d)).all(|d| std::str::from_utf8(&d.2).is_ok());
    #[derive(PartialEq)]
    enum Enc {
        Utf8Declare,
        Utf8,
        Latin1,
        Ascii,
    }
    let enc = match charset.as_deref() {
        None if kept_is_utf8 => Enc::Utf8Declare,
        None => Enc::Ascii,
        Some(c) if c == &UTF8_ESC[..] => Enc::Utf8,
        Some(c) if c == &LATIN1_ESC[..] => Enc::Latin1,
        Some(_) => Enc::Ascii,
    };
    // under a character set that is declared only now, a dataset passed through has to be UTF-8 itself; else it is written anew
    said.retain(|ds| enc != Enc::Utf8Declare || passed.iter().filter(|d| d.1 == *ds).all(|d| std::str::from_utf8(&d.2).is_ok()));
    let mut add: Vec<Dataset> = passed.into_iter().filter(|d| said.contains(&d.1)).collect();
    for (ds, text) in &texts {
        if *ds != 25 && said.contains(ds) {
            continue;
        }
        let bytes = match enc {
            Enc::Utf8Declare | Enc::Utf8 => text.as_bytes().to_vec(),
            Enc::Latin1 => text.chars().map(|c| u8::try_from(c as u32).map_err(|_| Reason("Zeichensatz"))).collect::<R<Vec<u8>>>()?,
            Enc::Ascii if text.is_ascii() => text.as_bytes().to_vec(),
            Enc::Ascii => return Err(Reason("Zeichensatz")),
        };
        add.push((2, *ds, bytes));
    }
    // keywords of other programs stay as they are
    add.extend(wish.iim_keep.iter().map(|k| (2, 25, k.clone())));
    sets.extend(add);
    if enc == Enc::Utf8Declare && !sets.is_empty() {
        sets.push((1, 90, UTF8_ESC.to_vec()));
    }
    if sets.is_empty() {
        return Ok(Vec::new());
    }
    sets.sort_by_key(|d| (d.0, d.1));
    Ok(sets)
}

/// `s` cut to at most `max` bytes at a character boundary.
fn clip_bytes_str(s: &str, max: usize) -> String {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

// ───────────────────────────────────────────────────────────────────────── together

/// The outcome for one file.
#[derive(Debug, PartialEq)]
pub enum Plan {
    /// the file already says all of it
    Unchanged,
    Write { xmp: String, iim: Vec<Dataset> },
}

/// Unix seconds as `YYYY-MM-DDThh:mm:ssZ`.
pub fn iso_utc(t: i64) -> String {
    let (days, rem) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    // civil from days (H. Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn fold(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    s.trim().nfc().collect::<String>().to_lowercase()
}

/// An IPTC text as the file's declared character set (1:90) reads it: UTF-8 when declared (or undeclared and valid),
/// Latin-1 when declared (or as the last resort for undeclared text that is no UTF-8).
fn iim_text(bytes: &[u8], charset: Option<&[u8]>) -> String {
    let latin1 = || bytes.iter().map(|&b| b as char).collect::<String>();
    match charset {
        Some(c) if c == &LATIN1_ESC[..] => latin1(),
        _ => std::str::from_utf8(bytes).map(str::to_string).unwrap_or_else(|_| latin1()),
    }
}

/// The entries of a list property as the packet has them.
fn list_of(props: &BTreeMap<&str, String>, key: &str) -> Vec<String> {
    props.get(key).map(|v| v.split('\u{1}').filter(|k| !k.is_empty()).map(str::to_string).collect()).unwrap_or_default()
}

/// What to write into a file that has `old` embedded now. `now`: Unix seconds for `xmp:MetadataDate`.
pub fn plan(old: &photo_meta::jpeg_embed::Embedded, wish: &Wish, now: i64) -> R<Plan> {
    let old_props: BTreeMap<&str, String> = match old.xmp.as_deref() {
        Some(x) => {
            let x = joined(x)?;
            let doc = roxmltree::Document::parse(x.trim_start_matches('\u{feff}')).map_err(|_| XMP_BAD)?;
            props_of(one_description(&doc)?)
        }
        None => BTreeMap::new(),
    };
    let mut wish = wish.clone();
    let mut props = wish.props();
    // keywords: ours replace what graineo wrote before; keywords of the file that it did not write stay
    if let Some((subject, paths)) = &wish.keywords {
        let written: std::collections::HashSet<String> = list_of(&old_props, "graineo:Keywords").iter().map(|k| fold(k)).collect();
        let ours: std::collections::HashSet<String> = subject.iter().chain(paths).map(|k| fold(k)).collect();
        let keep = |list: Vec<String>| -> Vec<String> { list.into_iter().filter(|k| !ours.contains(&fold(k)) && !written.contains(&fold(k))).collect() };
        let foreign = (keep(list_of(&old_props, "dc:subject")), keep(list_of(&old_props, "lr:hierarchicalSubject")));
        // IPTC keywords (clipped to their dataset limit like ours)
        let clipped = |k: &String| fold(&clip_bytes_str(k, iim_limit(25)));
        let ours_iim: std::collections::HashSet<String> = subject.iter().map(clipped).collect();
        let written_iim: std::collections::HashSet<String> = list_of(&old_props, "graineo:Keywords").iter().map(clipped).collect();
        let file_charset: Option<&[u8]> = old.iim.iter().flatten().find(|d| d.0 == 1 && d.1 == 90).map(|d| d.2.as_slice());
        wish.iim_keep = old
            .iim
            .iter()
            .flatten()
            .filter(|d| d.0 == 2 && d.1 == 25)
            .filter(|d| {
                let t = fold(&iim_text(&d.2, file_charset));
                !ours_iim.contains(&t) && !written_iim.contains(&t) && !ours.contains(&t)
            })
            .map(|d| d.2.clone())
            .collect();
        for p in props.iter_mut() {
            let extra = match p.key {
                "dc:subject" => &foreign.0,
                "lr:hierarchicalSubject" => &foreign.1,
                _ => continue,
            };
            if !extra.is_empty() {
                p.values.get_or_insert_with(Vec::new).extend(extra.iter().cloned());
            }
        }
        let mut all: Vec<String> = Vec::new();
        for k in subject.iter().chain(paths) {
            if !all.contains(k) {
                all.push(k.clone());
            }
        }
        props.push(Prop { key: "graineo:Keywords", values: if all.is_empty() { None } else { Some(all) } });
    }
    // a label text that no colour of graineo stands for is not taken away because the rating changed
    if let Some(had) = old_props.get("xmp:Label").filter(|t| !t.is_empty()) {
        if crate::label_names::active().from_text(had).is_none() {
            props.retain(|p| !(p.key == "xmp:Label" && p.values.is_none()));
        }
    }
    // texts: only what changed is touched (the other languages of a title are the file's, so is a creator list of several
    // entries unless the creator was changed)
    let same = |p: &Prop| -> bool {
        let (Some(v), Some(old)) = (&p.values, old_props.get(p.key)) else { return false };
        match shape_of(p.key) {
            Shape::Alt if v.len() == 1 => *old == v[0],
            Shape::Seq if v.len() == 1 => old.split('\u{1}').collect::<Vec<_>>().join("; ") == v[0],
            _ => false,
        }
    };
    props.retain(|p| !same(p));
    // texts that graineo wrote earlier (its list in the file) and no longer has: taken out again
    if let Some(prev) = old_props.get("graineo:Fields") {
        for name in prev.split(',').filter(|n| MANAGED.contains(n) && !wish.texts.iter().any(|t| t.0 == *n) && !wish.cleared.iter().any(|t| t.0 == *n)) {
            let key = MANAGED.iter().find(|k| **k == name).copied().unwrap_or("");
            props.push(Prop { key, values: None });
            wish.removed_iim.extend(iim_of(key));
        }
        if wish.texts.is_empty() {
            props.push(Prop { key: "graineo:Fields", values: None });
        }
    }
    // emptied texts: out of the IPTC block too; one that is no longer emptied (⌘Z) gets the file's value back
    wish.removed_iim.extend(wish.cleared.iter().filter_map(|t| t.1));
    if let Some(prev) = old_props.get(crate::xmp::CLEARED) {
        let back = std::mem::take(&mut wish.unset).into_iter().filter(|t| prev.split(',').any(|n| n == t.0) && !old_props.contains_key(t.0));
        for t in back {
            props.push(Prop { key: t.0, values: Some(vec![t.2.clone()]) });
            wish.texts.push(t);
        }
        if wish.cleared.is_empty() {
            props.push(Prop { key: crate::xmp::CLEARED, values: None });
        }
    }
    let wish = &wish;
    let new_iim = merge_iim(old.iim.as_deref(), wish)?;
    let iim_same = match old.iim.as_deref() {
        Some(o) => {
            let mut a = o.to_vec();
            let mut b = new_iim.clone();
            a.sort();
            b.sort();
            a == b
        }
        None => new_iim.is_empty(),
    };
    // the digest that says "XMP and IPTC were last in step": follows the block when we change the block, else not touched
    if !iim_same && old_props.contains_key("photoshop:LegacyIPTCDigest") {
        let digest = (!new_iim.is_empty()).then(|| {
            let block = photo_meta::jpeg_embed::iim_encode(&new_iim).unwrap_or_default();
            vec![photo_meta::jpeg_embed::iim_digest(&block).iter().map(|b| format!("{b:02X}")).collect::<String>()]
        });
        props.push(Prop { key: "photoshop:LegacyIPTCDigest", values: digest });
    }
    // without the date first: only a real change touches the file
    let xmp1 = merge_xmp(old.xmp.as_deref(), &props)?;
    let new_props = {
        let doc = roxmltree::Document::parse(xmp1.trim_start_matches('\u{feff}')).map_err(|_| Reason("Prüfung"))?;
        props_of(one_description(&doc)?)
    };
    if new_props == old_props && iim_same {
        return Ok(Plan::Unchanged);
    }
    let mut with_date = props;
    with_date.push(Prop { key: "xmp:MetadataDate", values: Some(vec![iso_utc(now)]) });
    let xmp = merge_xmp(old.xmp.as_deref(), &with_date)?;
    Ok(Plan::Write { xmp, iim: new_iim })
}

#[cfg(test)]
#[path = "embed_fields_tests.rs"]
pub(crate) mod tests;
