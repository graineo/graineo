/// The same on a file made elsewhere (a copy of a test JPEG, one that exiftool gave a real EXIF block):
/// `GRAINEO_EMBED_FILE=<copy.jpg> cargo test … embed_on_copy -- --ignored` writes `<copy>.after.jpg` next to it.
#[test]
#[ignore]
fn embed_on_copy() {
    let Some(src) = std::env::var_os("GRAINEO_EMBED_FILE").map(PathBuf::from) else { return };
    let l = lib("on-copy");
    let bytes = std::fs::read(&src).unwrap();
    let (file, p) = l.add("copy.jpg", &bytes);
    l.rate(file, 4);
    l.db.conn.execute("UPDATE image SET label = 1, rating_time = 1700000000 WHERE file = ?1", [file]).unwrap();
    l.keyword(file, "Orte|Rom", false, false);
    let image = l.image(file);
    l.db.conn.execute("INSERT INTO image_meta(image, title) VALUES(?1, 'Tränen am Meer') ON CONFLICT(image) DO UPDATE SET title = excluded.title", [image]).unwrap();
    assert_eq!(write(&l, file), Ok(Outcome::Written));
    std::fs::copy(&p, src.with_extension("after.jpg")).unwrap();
}

/// Sample pairs (before/after) for the check with other programs (exiftool, mdls): run by hand with
/// `GRAINEO_EMBED_SAMPLES=<folder> cargo test --release -p library embed_samples -- --ignored`.
#[test]
#[ignore]
fn embed_samples() {
    let Some(out) = std::env::var_os("GRAINEO_EMBED_SAMPLES").map(PathBuf::from) else { return };
    std::fs::create_dir_all(&out).unwrap();
    let base = jpeg_bytes(96, 64, true);
    // a file with foreign XMP (camera and gain-map properties), IPTC in Latin-1 with a foreign dataset
    let foreign_xmp = "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" x:xmptk=\"Camera\">\n <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  <rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:hdrgm=\"http://ns.adobe.com/hdr-gain-map/1.0/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmp:CreatorTool=\"Camera 1.0\" xmp:Rating=\"2\" hdrgm:Version=\"1.0\">\n   <dc:subject><rdf:Bag><rdf:li>sea</rdf:li></rdf:Bag></dc:subject>\n  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>";
    let latin1: Vec<photo_meta::jpeg_embed::Dataset> = vec![(2, 5, b"Alter T\xE4tel".to_vec()), (2, 40, b"Hinweis".to_vec()), (2, 80, b"M\xFCller".to_vec())];
    let foreign = photo_meta::jpeg_embed::rewrite(&base, foreign_xmp, &latin1).unwrap();
    std::fs::write(out.join("1-plain-before.jpg"), &base).unwrap();
    std::fs::write(out.join("2-foreign-before.jpg"), &foreign).unwrap();
    let l = lib("samples");
    for (name, bytes) in [("1-plain", &base), ("2-foreign", &foreign)] {
        let (file, p) = l.add(&format!("{name}.jpg"), bytes);
        l.rate(file, 4);
        l.db.conn.execute("UPDATE image SET label = 1, rating_time = 1700000000 WHERE file = ?1", [file]).unwrap();
        l.keyword(file, "Orte|Rom", false, false);
        l.keyword(file, "Tränen & 日本語", false, false);
        let image = l.image(file);
        l.db.conn.execute("INSERT INTO image_meta(image, title) VALUES(?1, 'Tränen am Meer, 日本語 ü') ON CONFLICT(image) DO UPDATE SET title = excluded.title", [image]).unwrap();
        l.db.conn.execute("UPDATE image SET caption = 'Eine Beschreibung\nmit zwei Zeilen', copyright = '© Test' WHERE id = ?1", [image]).unwrap();
        assert_eq!(write(&l, file), Ok(Outcome::Written));
        std::fs::copy(&p, out.join(format!("{name}-after.jpg"))).unwrap();
    }
}
