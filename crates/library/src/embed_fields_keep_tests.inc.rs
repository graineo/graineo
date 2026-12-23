// What belongs to others stays: label texts, languages, creator lists, keywords, IPTC datasets and their digest.

fn on_disk(xmp: &str, iim: Option<Vec<Dataset>>) -> photo_meta::jpeg_embed::Embedded {
    photo_meta::jpeg_embed::Embedded { xmp: Some(xmp.to_string()), iim, digest: None }
}

fn written(plan: Plan) -> (String, Vec<Dataset>) {
    match plan {
        Plan::Write { xmp, iim } => (xmp, iim),
        Plan::Unchanged => panic!("write expected"),
    }
}

#[test]
fn a_label_text_no_colour_stands_for_stays_when_the_rating_changes() {
    let old = on_disk(&FOREIGN.replace("xmp:Rating=\"2\"", "xmp:Rating=\"2\" xmp:Label=\"Hot pink\""), None);
    let w = Wish { stars: Some(3), label: Some(String::new()), rating_time: Some(5), ..Default::default() };
    let (xmp, _) = written(plan(&old, &w, 1).unwrap());
    let v = view(&xmp);
    assert_eq!((v["xmp:Rating"].as_str(), v["xmp:Label"].as_str()), ("3", "Hot pink"));
    // a colour word is graineo's: taken away when the library has no label
    let old = on_disk(&FOREIGN.replace("xmp:Rating=\"2\"", "xmp:Rating=\"2\" xmp:Label=\"Red\""), None);
    let (xmp, _) = written(plan(&old, &w, 1).unwrap());
    assert!(!view(&xmp).contains_key("xmp:Label"));
}

#[test]
fn only_the_default_entry_of_a_title_is_replaced_and_only_when_it_changed() {
    let old = on_disk(FOREIGN, None);
    // the text is the one the file has: the element is not touched at all
    let same = Wish { stars: Some(5), texts: vec![("dc:title", Some(5), "Old title".into())], rating_time: Some(5), ..Default::default() };
    let (xmp, _) = written(plan(&old, &same, 1).unwrap());
    assert!(xmp.contains("<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">Old title</rdf:li><rdf:li xml:lang=\"de\">Alter Titel</rdf:li></rdf:Alt></dc:title>"), "{xmp}");
    // changed: x-default replaced, German stays
    let new = Wish { texts: vec![("dc:title", Some(5), "New title".into())], ..Default::default() };
    let (xmp, _) = written(plan(&old, &new, 1).unwrap());
    assert!(xmp.contains("Alter Titel") && !xmp.contains("Old title"), "{xmp}");
    assert_eq!(view(&xmp)["dc:title"], "New title");
    // taken away again by graineo (it wrote it): only the default entry goes
    let after = on_disk(&xmp, None);
    let (gone, _) = written(plan(&after, &Wish::default(), 2).unwrap());
    assert!(gone.contains("Alter Titel"), "{gone}");
    assert!(!view(&gone).contains_key("dc:title"));
    // a title that has no default entry yet gets one first, the other languages stay
    let no_default = FOREIGN.replace("<rdf:li xml:lang=\"x-default\">Old title</rdf:li>", "");
    let (xmp, _) = written(plan(&on_disk(&no_default, None), &new, 1).unwrap());
    assert!(xmp.contains("Alter Titel") && view(&xmp)["dc:title"] == "New title", "{xmp}");
    assert!(xmp.find("x-default").unwrap() < xmp.find("Alter Titel").unwrap(), "the default comes first: {xmp}");
}

#[test]
fn a_creator_list_of_several_entries_is_replaced_only_when_the_creator_changed() {
    let two = FOREIGN.replace("<exif:Flash", "<dc:creator><rdf:Seq><rdf:li>Ann</rdf:li><rdf:li>Bob</rdf:li></rdf:Seq></dc:creator><exif:Flash");
    let old = on_disk(&two, None);
    let kept = Wish { stars: Some(5), texts: vec![("dc:creator", Some(80), "Ann; Bob".into())], rating_time: Some(5), ..Default::default() };
    let (xmp, _) = written(plan(&old, &kept, 1).unwrap());
    assert!(xmp.contains("<rdf:li>Ann</rdf:li><rdf:li>Bob</rdf:li>"), "{xmp}");
    let changed = Wish { stars: Some(5), texts: vec![("dc:creator", Some(80), "Cy".into())], rating_time: Some(5), ..Default::default() };
    let (xmp, _) = written(plan(&old, &changed, 1).unwrap());
    assert_eq!(view(&xmp)["dc:creator"], "Cy");
}

#[test]
fn keywords_of_others_stay_and_only_what_graineo_wrote_goes() {
    let first = Wish { keywords: Some((vec!["Rom".into(), "Paris".into()], vec!["Orte|Rom".into(), "Paris".into()])), keyword_time: Some(5), ..Default::default() };
    let (xmp, _) = written(plan(&on_disk(FOREIGN, None), &first, 1).unwrap());
    let v = view(&xmp);
    assert_eq!(v["dc:subject"], "Rom\u{1}Paris\u{1}sea", "ours and the file's own \"sea\"");
    assert_eq!(v["lr:hierarchicalSubject"], "Orte|Rom\u{1}Paris");
    assert_eq!(v["graineo:Keywords"], "Rom\u{1}Paris\u{1}Orte|Rom", "what graineo wrote is remembered");
    // another program adds "Berlin"; later the library drops "Paris": Paris goes (graineo wrote it), sea and Berlin stay
    let other = xmp.replace("<rdf:li>sea</rdf:li>", "<rdf:li>sea</rdf:li><rdf:li>Berlin</rdf:li>");
    let second = Wish { keywords: Some((vec!["Rom".into()], vec!["Orte|Rom".into()])), keyword_time: Some(6), ..Default::default() };
    let (xmp2, _) = written(plan(&on_disk(&other, None), &second, 2).unwrap());
    let v = view(&xmp2);
    assert_eq!(v["dc:subject"], "Rom\u{1}sea\u{1}Berlin");
    assert_eq!(v["lr:hierarchicalSubject"], "Orte|Rom");
    assert_eq!(v["graineo:Keywords"], "Rom\u{1}Orte|Rom");
    // all of ours gone: the foreign ones stay, the memory goes
    let none = Wish { keywords: Some((Vec::new(), Vec::new())), keyword_time: Some(7), ..Default::default() };
    let (xmp3, _) = written(plan(&on_disk(&xmp2, None), &none, 3).unwrap());
    let v = view(&xmp3);
    assert_eq!(v["dc:subject"], "sea\u{1}Berlin");
    assert!(!v.contains_key("graineo:Keywords") && !v.contains_key("lr:hierarchicalSubject"));
}

#[test]
fn iptc_keywords_of_others_and_binary_datasets_stay_byte_for_byte() {
    let first = Wish { keywords: Some((vec!["Rom".into(), "Paris".into()], vec!["Rom".into(), "Paris".into()])), keyword_time: Some(5), ..Default::default() };
    let (xmp, _) = written(plan(&on_disk(FOREIGN, None), &first, 1).unwrap());
    // an old file of Windows with undeclared text, a keyword of it that is no UTF-8, a binary preview, one of ours (Paris)
    let old: Vec<Dataset> = vec![(1, 0, vec![0, 4]), (2, 25, b"M\xFCnchen".to_vec()), (2, 25, b"Paris".to_vec()), (2, 25, b"sea".to_vec()), (2, 80, b"M\xFCller".to_vec()), (2, 202, vec![0xFF, 0xD8, 0xFF, 0xFE, 0x80])];
    let second = Wish { keywords: Some((vec!["Rom".into()], vec!["Rom".into()])), keyword_time: Some(6), ..Default::default() };
    let (_, iim) = written(plan(&on_disk(&xmp, Some(old)), &second, 2).unwrap());
    let kw: Vec<&Vec<u8>> = iim.iter().filter(|d| d.0 == 2 && d.1 == 25).map(|d| &d.2).collect();
    assert!(kw.contains(&&b"M\xFCnchen".to_vec()) && kw.contains(&&b"sea".to_vec()) && kw.contains(&&b"Rom".to_vec()), "{kw:?}");
    assert!(!kw.contains(&&b"Paris".to_vec()), "graineo wrote Paris, it is taken out");
    assert!(iim.contains(&(2, 80, b"M\xFCller".to_vec())) && iim.contains(&(2, 202, vec![0xFF, 0xD8, 0xFF, 0xFE, 0x80])) && iim.contains(&(1, 0, vec![0, 4])));
    assert_eq!(iim.iter().filter(|d| d.0 == 1 && d.1 == 90).count(), 0, "no declaration over text that is not UTF-8");
}

#[test]
fn ours_are_written_in_the_character_set_the_file_declares() {
    let latin1: Vec<Dataset> = vec![(1, 90, LATIN1_ESC.to_vec()), (2, 80, b"M\xFCller".to_vec())];
    let city = |t: &str| Wish { texts: vec![("photoshop:City", Some(90), t.into())], ..Default::default() };
    let out = merge_iim(Some(&latin1), &city("Köln")).unwrap();
    assert!(out.contains(&(2, 90, b"K\xF6ln".to_vec())) && out.contains(&(2, 80, b"M\xFCller".to_vec())));
    assert_eq!(out.iter().find(|d| d.0 == 1 && d.1 == 90).map(|d| d.2.clone()), Some(LATIN1_ESC.to_vec()), "the declaration stays");
    assert_eq!(merge_iim(Some(&latin1), &city("東京")), Err(Reason("Zeichensatz")));
    // UTF-8 declared: ours UTF-8, the others untouched
    let utf8: Vec<Dataset> = vec![(1, 90, UTF8_ESC.to_vec()), (2, 80, "Müller".as_bytes().to_vec())];
    let out = merge_iim(Some(&utf8), &city("東京")).unwrap();
    assert!(out.contains(&(2, 90, "東京".as_bytes().to_vec())) && out.contains(&(2, 80, "Müller".as_bytes().to_vec())));
}

#[test]
fn the_digest_of_the_iptc_block_in_the_packet_follows_the_block_only_when_it_changes() {
    let digest = "00112233445566778899AABBCCDDEEFF";
    let with_digest = FOREIGN.replace("xmp:Rating=\"2\"", &format!("xmlns:photoshop=\"http://ns.adobe.com/photoshop/1.0/\" photoshop:LegacyIPTCDigest=\"{digest}\" xmp:Rating=\"2\""));
    let old = on_disk(&with_digest, Some(vec![(1, 90, UTF8_ESC.to_vec()), (2, 5, b"A".to_vec())]));
    // only the rating changes: the block stays, the digest stays
    let stars = Wish { stars: Some(5), rating_time: Some(5), ..Default::default() };
    let (xmp, iim) = written(plan(&old, &stars, 1).unwrap());
    assert_eq!(iim, vec![(1, 90, UTF8_ESC.to_vec()), (2, 5, b"A".to_vec())]);
    assert_eq!(view(&xmp)["photoshop:LegacyIPTCDigest"], digest);
    // the block changes: the digest is that of the new block
    let title = Wish { texts: vec![("dc:title", Some(5), "Neu".into())], ..Default::default() };
    let (xmp, iim) = written(plan(&old, &title, 1).unwrap());
    let md5: String = photo_meta::jpeg_embed::iim_digest(&photo_meta::jpeg_embed::iim_encode(&iim).unwrap()).iter().map(|b| format!("{b:02X}")).collect();
    assert_eq!(view(&xmp)["photoshop:LegacyIPTCDigest"], md5);
    // a packet that never had one does not get one
    let (xmp, _) = written(plan(&on_disk(FOREIGN, Some(vec![(2, 5, b"A".to_vec())])), &title, 1).unwrap());
    assert!(!view(&xmp).contains_key("photoshop:LegacyIPTCDigest"));
}
