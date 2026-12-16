//! The sidecar writer with "develop settings also as Camera Raw settings" (`library::xmp_crs`, `rawdev::crs_out`):
//! the real way from the library into the file, foreign values untouched, our block removed when switched off, and
//! graineo's own Lightroom reading takes the values back.

use develop::Settings;
use library::db::Db;

#[test]
fn sidecar_carries_camera_raw_settings_and_keeps_foreign_ones() {
    library::xmp_crs::register(rawdev::crs_out::mapper);
    let dir = std::env::temp_dir().join(format!("graineo-crs-{}-{}", std::process::id(), library::now()));
    std::fs::create_dir_all(&dir).unwrap();
    for n in ["IMG_1.CR3", "IMG_2.CR3", "IMG_3.JPG"] {
        std::fs::write(dir.join(n), b"no real image").unwrap();
    }
    let db = Db::open(&dir.join("library.sqlite")).unwrap();
    db.conn
        .execute_batch(&format!(
            "INSERT INTO root_folder(id, path, name, origin) VALUES(1, '{}/', 'test', 'own');
             INSERT INTO folder(id, root, path) VALUES(1, 1, '');
             INSERT INTO file(id, folder, name, format, orientation, status) VALUES(1, 1, 'IMG_1.CR3', 'CR3', 6, 0), (2, 1, 'IMG_2.CR3', 'CR3', 1, 0), (3, 1, 'IMG_3.JPG', 'JPG', 1, 0);
             INSERT INTO image(id, file, stars, flag, label) VALUES(1, 1, 0, -1, 3), (2, 2, 4, 0, 0), (3, 3, 2, 0, 0);",
            dir.display()
        ))
        .unwrap();
    let mut s = Settings::default();
    s.exposure = 0.5;
    s.raw.texture = 0.2;
    s.crop = [0.5, 0.5, 0.8, 0.6];
    let json = serde_json::to_string(&s).unwrap();
    for f in 1..=3 {
        library::store::put_settings(&db.conn, f, None, Some(&json), library::now()).unwrap();
    }
    // a sidecar Lightroom wrote for photo 2: its values stay
    let foreign = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  <rdf:Description rdf:about=\"\"\n    xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\"\n   crs:Exposure2012=\"-1.30\"\n   crs:HasSettings=\"True\">\n  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n";
    std::fs::write(dir.join("IMG_2.xmp"), foreign).unwrap();

    std::env::set_var("GRAINEO_LIBRARY_CRS", "1");
    for f in 1..=3 {
        library::store::write_sidecar_from_library(&db, f, true).unwrap();
    }
    let one = std::fs::read_to_string(dir.join("IMG_1.xmp")).unwrap();
    for want in ["crs:Exposure2012=\"+0.50\"", "crs:Texture=\"20\"", "crs:HasCrop=\"True\"", "crs:RawFileName=\"IMG_1.CR3\"", "graineo:CameraRawSettings=\"1\"", "xmp:Rating=\"-1\"", "xmp:Label=\"Green\"", "<graineo:DevelopSettings>"] {
        assert!(one.contains(want), "{want} missing:\n{one}");
    }
    // graineo's own Lightroom reading takes them back (the camera turned the photo a quarter: crop in the upright image)
    let img = rawdev::lightroom::ImageContext { camera_short: "", looks: &[], orientation: 1, finished: false, size: [6000, 4000], as_shot: None };
    let back = rawdev::lightroom::to_settings(&rawdev::lightroom::from_xmp(&one), &img, &Settings::default());
    assert!((back.exposure - 0.5).abs() < 1e-6 && (back.raw.texture - 0.2).abs() < 1e-6, "{} {}", back.exposure, back.raw.texture);
    for i in 0..4 {
        assert!((back.crop[i] - s.crop[i]).abs() < 1e-4, "{:?}", back.crop);
    }
    let library::xmp::ReadResult::Ok(v) = library::xmp::read(&dir.join("IMG_1.xmp")) else { panic!("not readable") };
    assert_eq!((v.stars, v.flag, v.label), (0, -1, 3), "rejected, no stars, green");

    let two = std::fs::read_to_string(dir.join("IMG_2.xmp")).unwrap();
    assert!(two.contains("crs:Exposure2012=\"-1.30\"") && !two.contains("+0.50") && !two.contains("graineo:CameraRawSettings"), "foreign values stay:\n{two}");
    // Fremdbestand: a sidecar of another program stays untouched by default (setting `writeForeignSidecars` off):
    // only graineo's own fields may be added, never the foreign rating/label/keywords
    assert!(!two.contains("xmp:Rating=\"4\""), "foreign fields stay untouched by default:\n{two}");
    let three = std::fs::read_to_string(dir.join("IMG_3.xmp")).unwrap();
    assert!(!three.contains("crs:"), "finished images get none:\n{three}");

    // switched off: our block goes, the rest stays
    std::env::set_var("GRAINEO_LIBRARY_CRS", "0");
    library::store::write_sidecar_from_library(&db, 1, true).unwrap();
    library::store::write_sidecar_from_library(&db, 2, true).unwrap();
    let one = std::fs::read_to_string(dir.join("IMG_1.xmp")).unwrap();
    assert!(!one.contains("crs:Exposure2012") && !one.contains("graineo:CameraRawSettings") && one.contains("<graineo:DevelopSettings>"), "{one}");
    assert!(std::fs::read_to_string(dir.join("IMG_2.xmp")).unwrap().contains("crs:Exposure2012=\"-1.30\""));
    let _ = std::fs::remove_dir_all(&dir);
}
