//! Tests of the merge of the library's values into XMP packets and IPTC datasets that are already there.

use super::*;

fn set(key: &'static str, v: &[&str]) -> Prop {
    Prop { key, values: Some(v.iter().map(|s| s.to_string()).collect()) }
}

const FOREIGN: &str = "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" x:xmptk=\"Camera\">\n <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  <rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:exif=\"http://ns.adobe.com/exif/1.0/\" xmlns:hdrgm=\"http://ns.adobe.com/hdr-gain-map/1.0/\" xmlns:xmpNote=\"http://ns.adobe.com/xmp/note/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmp:Rating=\"2\" xmp:CreatorTool=\"Cam 1.0\" exif:ExposureTime=\"1/250\" hdrgm:Version=\"1.0\" xmpNote:HasExtendedXMP=\"0123456789ABCDEF0123456789ABCDEF\">\n   <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">Old title</rdf:li><rdf:li xml:lang=\"de\">Alter Titel</rdf:li></rdf:Alt></dc:title>\n   <dc:subject><rdf:Bag><rdf:li>sea</rdf:li></rdf:Bag></dc:subject>\n   <exif:Flash rdf:parseType=\"Resource\"><exif:Fired>False</exif:Fired></exif:Flash>\n  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n                                          \n                                          \n<?xpacket end=\"w\"?>";

fn view(x: &str) -> BTreeMap<&'static str, String> {
    let doc = roxmltree::Document::parse(x.trim_start_matches('\u{feff}')).unwrap();
    props_of(one_description(&doc).unwrap())
}

#[test]
fn foreign_properties_stay_and_ours_are_set() {
    let out = merge_xmp(Some(FOREIGN), &[set("xmp:Rating", &["4"]), set("xmp:Label", &["Red"]), set("dc:title", &["Neuer Titel"]), set("dc:subject", &["sea", "Rom"]), set("lr:hierarchicalSubject", &["Orte|Rom", "sea"]), set("graineo:RatingTime", &["1700000000"])]).unwrap();
    // everything foreign is character for character there
    for keep in ["xmp:CreatorTool=\"Cam 1.0\"", "exif:ExposureTime=\"1/250\"", "hdrgm:Version=\"1.0\"", "xmpNote:HasExtendedXMP=\"0123456789ABCDEF0123456789ABCDEF\"", "<exif:Flash rdf:parseType=\"Resource\"><exif:Fired>False</exif:Fired></exif:Flash>", "x:xmptk=\"Camera\""] {
        assert!(out.contains(keep), "{keep} in {out}");
    }
    let v = view(&out);
    assert_eq!(v["xmp:Rating"], "4");
    assert_eq!(v["xmp:Label"], "Red");
    assert_eq!(v["dc:title"], "Neuer Titel", "the default entry is replaced");
    assert!(out.contains("Alter Titel") && out.contains("xml:lang=\"de\""), "the other language stays: {out}");
    assert_eq!(v["dc:subject"], "sea\u{1}Rom");
    assert_eq!(v["lr:hierarchicalSubject"], "Orte|Rom\u{1}sea");
    assert_eq!(v["graineo:RatingTime"], "1700000000");
    // the new namespaces were declared where they were not
    assert!(out.contains("xmlns:lr=") && out.contains("xmlns:graineo="));
    // the padding is gone, the wrapper stays
    assert!(out.starts_with("<?xpacket begin=") && out.ends_with("</x:xmpmeta>\n<?xpacket end=\"w\"?>"));
    // removing
    let gone = merge_xmp(Some(&out), &[Prop { key: "xmp:Label", values: None }, Prop { key: "dc:subject", values: None }, Prop { key: "lr:hierarchicalSubject", values: None }]).unwrap();
    let v = view(&gone);
    assert!(!v.contains_key("xmp:Label") && !v.contains_key("dc:subject") && v["xmp:Rating"] == "4");
}

#[test]
fn new_packet_self_closing_description_and_prefix_variants() {
    let fresh = merge_xmp(None, &[set("xmp:Rating", &["3"]), set("dc:creator", &["Ä Ö 日本語"]), set("dc:description", &["Zeile 1\nZeile 2 & <b>"])]).unwrap();
    let v = view(&fresh);
    assert_eq!(v["xmp:Rating"], "3");
    assert_eq!(v["dc:creator"], "Ä Ö 日本語");
    assert_eq!(v["dc:description"], "Zeile 1\nZeile 2 & <b>");
    // `<rdf:Description .../>` with other prefixes for the same namespaces
    let odd = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><r:RDF xmlns:r=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><r:Description r:about=\"\" xmlns:basic=\"http://ns.adobe.com/xap/1.0/\" xmlns:dublin=\"http://purl.org/dc/elements/1.1/\" basic:Rating=\"1\" basic:Nickname=\"x\"/></r:RDF></x:xmpmeta>";
    let out = merge_xmp(Some(odd), &[set("xmp:Rating", &["5"]), set("dc:title", &["T"])]).unwrap();
    assert!(out.contains("basic:Nickname=\"x\"") && out.contains("<dublin:title><r:Alt>"), "{out}");
    let v = view(&out);
    assert_eq!((v["xmp:Rating"].as_str(), v["dc:title"].as_str()), ("5", "T"));
}

#[test]
fn unusual_packets_are_refused() {
    let two = FOREIGN.replace("</rdf:RDF>", "<rdf:Description rdf:about=\"other\"/></rdf:RDF>");
    assert_eq!(merge_xmp(Some(&two), &[set("xmp:Rating", &["1"])]), Err(XMP_BAD));
    let clash = FOREIGN.replace("xmlns:dc=\"http://purl.org/dc/elements/1.1/\"", "xmlns:dc=\"http://example.org/other/\"");
    assert_eq!(merge_xmp(Some(&clash), &[set("dc:subject", &["a"])]), Err(XMP_BAD), "a prefix bound to another namespace");
    assert_eq!(merge_xmp(Some("<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF"), &[]), Err(XMP_BAD), "not well-formed");
    let dtd = "<!DOCTYPE a [<!ENTITY b \"c\">]><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"/>";
    assert_eq!(merge_xmp(Some(dtd), &[]), Err(XMP_BAD));
    let big = "x".repeat(70_000);
    assert_eq!(merge_xmp(None, &[set("dc:description", &[&big])]), Err(Reason("zu viele Metadaten")));
}

/// A packet as exiftool writes it: one description per namespace.
const SPREAD: &str = "<?xpacket begin='\u{feff}' id='W5M0MpCehiHzreSzNTczkc9d'?>\n<x:xmpmeta xmlns:x='adobe:ns:meta/' x:xmptk='Image::ExifTool 12.76'>\n<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'>\n\n <rdf:Description rdf:about=''\n  xmlns:dc='http://purl.org/dc/elements/1.1/'>\n  <dc:subject>\n   <rdf:Bag>\n    <rdf:li>sea</rdf:li>\n   </rdf:Bag>\n  </dc:subject>\n  <dc:title>\n   <rdf:Alt>\n    <rdf:li xml:lang='x-default'>Old</rdf:li>\n    <rdf:li xml:lang='de'>Alt &gt; neu</rdf:li>\n   </rdf:Alt>\n  </dc:title>\n </rdf:Description>\n\n <!-- note -->\n <rdf:Description rdf:about=''\n  xmlns:foo='http://example.org/foo/' foo:Mark='a > b'>\n  <foo:List rdf:parseType='Resource'><foo:A>1</foo:A></foo:List>\n </rdf:Description>\n\n <rdf:Description rdf:about=''\n  xmlns:xmp='http://ns.adobe.com/xap/1.0/'>\n  <xmp:CreatorTool>Cam</xmp:CreatorTool>\n  <xmp:Rating>2</xmp:Rating>\n </rdf:Description>\n</rdf:RDF>\n</x:xmpmeta>\n<?xpacket end='w'?>";

#[test]
fn a_packet_in_several_blocks_is_joined_and_loses_nothing() {
    let old = photo_meta::jpeg_embed::Embedded { xmp: Some(SPREAD.to_string()), ..Default::default() };
    let w = Wish { stars: Some(5), rating_time: Some(7), texts: vec![("dc:title", Some(5), "New".into())], ..Default::default() };
    let Plan::Write { xmp, iim } = plan(&old, &w, 1).unwrap() else { panic!("write expected") };
    let v = view(&xmp);
    assert_eq!((v["xmp:Rating"].as_str(), v["dc:title"].as_str(), v["dc:subject"].as_str()), ("5", "New", "sea"));
    assert_eq!((xmp.matches("<rdf:Description").count(), xmp.matches("xmp:Rating").count()), (1, 1), "{xmp}");
    for keep in ["foo:Mark='a > b'", "<foo:List rdf:parseType='Resource'><foo:A>1</foo:A></foo:List>", "<xmp:CreatorTool>Cam</xmp:CreatorTool>", "<rdf:li xml:lang='de'>Alt &gt; neu</rdf:li>", "<!-- note -->", "x:xmptk='Image::ExifTool 12.76'"] {
        assert!(xmp.contains(keep), "{keep} in {xmp}");
    }
    // written once, the file says it all
    let embedded = photo_meta::jpeg_embed::Embedded { xmp: Some(xmp), iim: Some(iim), digest: None };
    assert_eq!(plan(&embedded, &w, 2).unwrap(), Plan::Unchanged);
    // nothing to say: the blocks stay as they are, the file is not touched
    assert_eq!(plan(&old, &Wish::default(), 1).unwrap(), Plan::Unchanged);
    let with_bom = format!("\u{feff}{SPREAD}");
    assert!(merge_xmp(Some(&with_bom), &[set("xmp:Rating", &["1"])]).unwrap().starts_with("\u{feff}<?xpacket"));
}

/// Packets of several blocks that are not joined: name of the case and packet.
pub(crate) fn doubtful_blocks() -> Vec<(&'static str, String)> {
    let xmp_block = "<rdf:Description rdf:about=''\n  xmlns:xmp='http://ns.adobe.com/xap/1.0/'>";
    let change = |from: &str, to: &str| {
        assert!(SPREAD.contains(from), "{from}");
        SPREAD.replacen(from, to, 1)
    };
    vec![
        ("a rating in two blocks", change("foo:Mark='a > b'>", "xmlns:xmp='http://ns.adobe.com/xap/1.0/' xmp:Rating='4'>")),
        ("the same rating in two blocks", change("foo:Mark='a > b'>", "xmlns:xmp='http://ns.adobe.com/xap/1.0/' xmp:Rating='2'>")),
        ("another subject", change(xmp_block, &xmp_block.replace("about=''", "about='uuid:1'"))),
        ("a prefix with two meanings", change("xmlns:foo='http://example.org/foo/' foo:Mark='a > b'>\n  <foo:List rdf:parseType='Resource'><foo:A>1</foo:A></foo:List>", "xmlns:dc='http://example.org/foo/' dc:Mark='1'>")),
        ("a language for a whole block", change("foo:Mark='a > b'", "foo:Mark='a > b' xml:lang='de'")),
        ("a default namespace", change("xmlns:dc='http://purl.org/dc/elements/1.1/'>", "xmlns:dc='http://purl.org/dc/elements/1.1/' xmlns='http://example.org/d/'>").replace("<xmp:CreatorTool>Cam</xmp:CreatorTool>", "<Tool>Cam</Tool>")),
        ("text between properties", change("<xmp:CreatorTool>", "loose <xmp:CreatorTool>")),
        ("a node of another kind", change("</rdf:RDF>", "<foo xmlns='http://example.org/'/></rdf:RDF>")),
        ("a second RDF", change("</x:xmpmeta>", "<rdf:RDF xmlns:rdf='http://www.w3.org/1999/02/22-rdf-syntax-ns#'/></x:xmpmeta>")),
        ("cut in the second block", SPREAD[..SPREAD.find("<foo:A>").unwrap()].to_string()),
        ("cut between the blocks", SPREAD[..SPREAD.find("<!-- note").unwrap()].to_string()),
        ("cut in the last block", SPREAD[..SPREAD.find("</rdf:RDF>").unwrap()].to_string()),
    ]
}

#[test]
fn blocks_that_cannot_be_joined_without_a_doubt_are_refused() {
    let w = Wish { stars: Some(5), rating_time: Some(7), ..Default::default() };
    for (case, packet) in doubtful_blocks() {
        assert_eq!(merge_xmp(Some(&packet), &[set("xmp:Rating", &["5"])]), Err(XMP_BAD), "{case}");
        let old = photo_meta::jpeg_embed::Embedded { xmp: Some(packet), ..Default::default() };
        assert_eq!(plan(&old, &w, 1), Err(XMP_BAD), "{case}");
    }
}

pub(crate) fn spread_packet() -> &'static str {
    SPREAD
}

fn wish_with(stars: u8, keywords: &[&str], never: bool) -> Wish {
    Wish {
        stars: Some(stars),
        keywords: Some((keywords.iter().map(|s| s.to_string()).collect(), keywords.iter().map(|s| s.to_string()).collect())),
        keywords_never_set: never,
        texts: vec![("dc:title", Some(5), "Tränen".into()), ("photoshop:City", Some(90), "東京".into())],
        rating_time: Some(1_700_000_000),
        keyword_time: Some(1_700_000_001),
        ..Default::default()
    }
}

#[test]
fn plan_is_stable_and_a_second_run_changes_nothing() {
    let w = wish_with(4, &["sea", "Rom"], false);
    let Plan::Write { xmp, iim } = plan(&Default::default(), &w, 1_800_000_000).unwrap() else { panic!("write expected") };
    assert!(xmp.contains("xmp:MetadataDate=\"2027-01-15T08:00:00Z\""), "{xmp}");
    let embedded = photo_meta::jpeg_embed::Embedded { xmp: Some(xmp), iim: Some(iim.clone()), digest: None };
    // same wish later: nothing to do, the date does not move
    assert_eq!(plan(&embedded, &w, 1_900_000_000).unwrap(), Plan::Unchanged);
    // a changed rating writes again
    assert!(matches!(plan(&embedded, &wish_with(5, &["sea", "Rom"], false), 1_900_000_000).unwrap(), Plan::Write { .. }));
    // the IIM: UTF-8 declared, keywords and texts in their datasets, in order
    assert_eq!(iim[0], (1, 90, vec![0x1B, 0x25, 0x47]));
    assert!(iim.iter().any(|d| d.0 == 2 && d.1 == 5 && d.2 == "Tränen".as_bytes()));
    assert!(iim.iter().any(|d| d.0 == 2 && d.1 == 90 && d.2 == "東京".as_bytes()));
    assert_eq!(iim.iter().filter(|d| d.1 == 25).count(), 2);
    assert!(iim.windows(2).all(|p| (p[0].0, p[0].1) <= (p[1].0, p[1].1)));
}

#[test]
fn what_the_library_never_set_is_not_overwritten_or_dropped() {
    // the file has a rating of 2 and the keyword "sea"; the library has never set anything
    let old = photo_meta::jpeg_embed::Embedded { xmp: Some(FOREIGN.to_string()), ..Default::default() };
    let nothing = Wish::default();
    assert_eq!(plan(&old, &nothing, 1).unwrap(), Plan::Unchanged);
    // it has keywords of its own that do not include the file's "sea": the file's stay, ours are added
    let w = Wish { keywords: Some((vec!["Rom".into()], vec!["Rom".into()])), keywords_never_set: true, ..Default::default() };
    let Plan::Write { xmp, .. } = plan(&old, &w, 1).unwrap() else { panic!() };
    assert_eq!(view(&xmp)["dc:subject"], "Rom\u{1}sea");
    // after the library changed its keywords once, it decides
    let w = Wish { keywords: Some((vec!["Rom".into()], vec!["Rom".into()])), keywords_never_set: false, keyword_time: Some(5), ..Default::default() };
    let Plan::Write { xmp, .. } = plan(&old, &w, 1).unwrap() else { panic!() };
    assert_eq!(view(&xmp)["dc:subject"], "Rom\u{1}sea", "a keyword graineo never wrote stays, also after the library changed its own");
    assert_eq!(view(&xmp)["xmp:Rating"], "2", "the rating of the file stays");
}

#[test]
fn iim_foreign_datasets_charsets_and_limits() {
    let w = wish_with(1, &["a"], false);
    // Latin-1 file without declaration: foreign datasets stay byte for byte, nothing is recoded or declared; ours (UTF-8
    // text here) do not fit an undeclared set of unknown kind
    let old: Vec<Dataset> = vec![(1, 0, vec![0, 4]), (2, 80, b"M\xFCller".to_vec()), (2, 40, b"keep me".to_vec())];
    assert_eq!(merge_iim(Some(&old), &w), Err(Reason("Zeichensatz")));
    let ascii = Wish { texts: vec![("photoshop:City", Some(90), "Rome".into())], ..Default::default() };
    let out = merge_iim(Some(&old), &ascii).unwrap();
    assert!(out.contains(&(2, 80, b"M\xFCller".to_vec())) && out.contains(&(2, 40, b"keep me".to_vec())) && out.contains(&(1, 0, vec![0, 4])) && out.contains(&(2, 90, b"Rome".to_vec())));
    assert_eq!(out.iter().filter(|d| d.0 == 1 && d.1 == 90).count(), 0, "no character set is declared over text that is not UTF-8");
    // an unknown charset with non-ASCII text: refused
    let weird = vec![(1u8, 90u8, vec![0x1B, 0x2D, 0x47]), (2, 80, vec![0xE4])];
    assert_eq!(merge_iim(Some(&weird), &w), Err(Reason("Zeichensatz")));
    // limits at character boundaries
    let long = Wish { texts: vec![("photoshop:City", Some(90), "ä".repeat(40))], ..Default::default() };
    let out = merge_iim(None, &long).unwrap();
    let city = out.iter().find(|d| d.1 == 90 && d.0 == 2).unwrap();
    assert_eq!(city.2.len(), 32);
    assert!(std::str::from_utf8(&city.2).is_ok());
    // nothing to write and nothing there: no block
    assert_eq!(merge_iim(None, &Wish::default()).unwrap(), Vec::<Dataset>::new());
}

#[test]
fn iso_dates() {
    assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
    assert_eq!(iso_utc(1_700_000_000), "2023-11-14T22:13:20Z");
    assert_eq!(iso_utc(951_782_400), "2000-02-29T00:00:00Z");
}
include!("embed_fields_removal_tests.inc.rs");
include!("embed_fields_keep_tests.inc.rs");

#[test]
fn latin1_iim_keywords_do_not_double_up_over_repeated_writes() {
    // a file that declares Latin-1 and already has "Köln" (K\xF6ln) among its IPTC keywords
    let iim: Vec<Dataset> = vec![(1, 90, LATIN1_ESC.to_vec()), (2, 25, b"K\xF6ln".to_vec()), (2, 25, b"Bonn".to_vec())];
    let mut embedded = photo_meta::jpeg_embed::Embedded { xmp: None, iim: Some(iim), digest: None };
    let mut w = Wish { keywords: Some((vec!["K\u{f6}ln".into()], vec!["K\u{f6}ln".into()])), keyword_time: Some(1), ..Default::default() };
    for round in 0..3i64 {
        w.rating_time = Some(10 + round);
        w.stars = Some(round as u8);
        if let Plan::Write { xmp, iim } = plan(&embedded, &w, 1_800_000_000 + round).unwrap() {
            embedded = photo_meta::jpeg_embed::Embedded { xmp: Some(xmp), iim: Some(iim), digest: None };
        }
        let kws: Vec<&[u8]> = embedded.iim.iter().flatten().filter(|d| d.0 == 2 && d.1 == 25).map(|d| d.2.as_slice()).collect();
        assert_eq!(kws.len(), 2, "round {round}: {kws:?}");
        assert!(kws.contains(&&b"K\xF6ln"[..]) && kws.contains(&&b"Bonn"[..]));
    }
    // decomposed spelling and other case count as the same keyword
    assert_eq!(fold("Ko\u{308}ln"), fold("K\u{f6}LN"));
}

#[test]
fn iim_texts_the_file_already_says_stay_byte_for_byte() {
    let utf8 = (1u8, 90u8, UTF8_ESC.to_vec());
    // a creator longer than the 32 bytes of its dataset, written whole by another program; the library has the same text
    let long = "Maximiliane von und zu Hohenlohe-Langenburg";
    assert!(long.len() > 32);
    let old: Vec<Dataset> = vec![utf8.clone(), (2, 80, long.as_bytes().to_vec()), (2, 120, b"old caption".to_vec())];
    let w = Wish { texts: vec![("dc:creator", Some(80), long.into()), ("dc:description", Some(120), "new caption".into())], ..Default::default() };
    let out = merge_iim(Some(&old), &w).unwrap();
    assert!(out.contains(&(2, 80, long.as_bytes().to_vec())), "the long creator is not cut");
    assert!(out.contains(&(2, 120, b"new caption".to_vec())) && !out.iter().any(|d| d.2 == b"old caption"), "a real change replaces");
    // nothing changed at all: the block is the old one
    let w = Wish { texts: vec![("dc:creator", Some(80), long.into()), ("dc:description", Some(120), "old caption".into())], ..Default::default() };
    let mut out = merge_iim(Some(&old), &w).unwrap();
    let mut was = old.clone();
    out.sort();
    was.sort();
    assert_eq!(out, was);
    // the file has the text cut to the limit (what graineo itself writes): also the same
    let cut: Vec<Dataset> = vec![utf8.clone(), (2, 80, long.as_bytes()[..32].to_vec())];
    let w = Wish { texts: vec![("dc:creator", Some(80), long.into())], ..Default::default() };
    assert!(merge_iim(Some(&cut), &w).unwrap().contains(&(2, 80, long.as_bytes()[..32].to_vec())));
    // several creators stay several
    let two: Vec<Dataset> = vec![utf8.clone(), (2, 80, b"Anna Beispiel".to_vec()), (2, 80, b"Bert Muster".to_vec()), (2, 90, b"Rom".to_vec())];
    let w = Wish { texts: vec![("dc:creator", Some(80), "Anna Beispiel; Bert Muster".into()), ("photoshop:City", Some(90), "Roma".into())], ..Default::default() };
    let out = merge_iim(Some(&two), &w).unwrap();
    assert_eq!(out.iter().filter(|d| d.0 == 2 && d.1 == 80).map(|d| d.2.clone()).collect::<Vec<_>>(), vec![b"Anna Beispiel".to_vec(), b"Bert Muster".to_vec()]);
    assert!(out.contains(&(2, 90, b"Roma".to_vec())));
    // a changed creator replaces all of them by one
    let w = Wish { texts: vec![("dc:creator", Some(80), "Carla Neu".into())], ..Default::default() };
    let out = merge_iim(Some(&two), &w).unwrap();
    assert_eq!(out.iter().filter(|d| d.0 == 2 && d.1 == 80).map(|d| d.2.clone()).collect::<Vec<_>>(), vec![b"Carla Neu".to_vec()]);
    // undeclared Latin-1 that is all ours: written anew as UTF-8 with the declaration, as before
    let latin: Vec<Dataset> = vec![(2, 80, b"M\xFCller".to_vec())];
    let w = Wish { texts: vec![("dc:creator", Some(80), "Müller".into()), ("photoshop:City", Some(90), "Köln".into())], ..Default::default() };
    let out = merge_iim(Some(&latin), &w).unwrap();
    assert!(out.contains(&(2, 80, "Müller".as_bytes().to_vec())) && out.contains(&(1, 90, UTF8_ESC.to_vec())));
}
