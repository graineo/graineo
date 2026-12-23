#[test]
fn a_text_taken_away_in_graineo_is_taken_out_of_the_file_again() {
    let with = Wish { texts: vec![("dc:title", Some(5), "Hallo".into()), ("photoshop:City", Some(90), "Rom".into())], ..Default::default() };
    let Plan::Write { xmp, iim } = plan(&Default::default(), &with, 1).unwrap() else { panic!() };
    assert_eq!(view(&xmp)["graineo:Fields"], "dc:title,photoshop:City");
    let on_disk = photo_meta::jpeg_embed::Embedded { xmp: Some(xmp), iim: Some(iim), digest: None };
    // the city goes (undo, cleared), the title stays
    let less = Wish { texts: vec![("dc:title", Some(5), "Hallo".into())], ..Default::default() };
    let Plan::Write { xmp, iim } = plan(&on_disk, &less, 2).unwrap() else { panic!() };
    let v = view(&xmp);
    assert_eq!((v["dc:title"].as_str(), v.contains_key("photoshop:City"), v["graineo:Fields"].as_str()), ("Hallo", false, "dc:title"));
    assert!(iim.iter().all(|d| !(d.0 == 2 && d.1 == 90)) && iim.iter().any(|d| d.0 == 2 && d.1 == 5));
    // everything gone: the list goes too; a file whose texts graineo never wrote keeps its own
    let on_disk = photo_meta::jpeg_embed::Embedded { xmp: Some(xmp), iim: Some(iim), digest: None };
    let Plan::Write { xmp, .. } = plan(&on_disk, &Wish::default(), 3).unwrap() else { panic!() };
    let v = view(&xmp);
    assert!(!v.contains_key("dc:title") && !v.contains_key("graineo:Fields"));
    let foreign = photo_meta::jpeg_embed::Embedded { xmp: Some(FOREIGN.to_string()), ..Default::default() };
    assert_eq!(plan(&foreign, &Wish::default(), 4).unwrap(), Plan::Unchanged);
}
