mod common;

use foreign_catalog::{detect, read, Confidence, Flag, ForeignPhoto, ReadOptions, SourceKind};
use std::fs;
use std::path::{Path, PathBuf};

fn data(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(rel)
}

fn one(path: &Path, kind: SourceKind) -> ForeignPhoto {
    let import = read(path, kind, &ReadOptions::default()).unwrap();
    assert_eq!(import.photos.len(), 1, "{}", path.display());
    import.photos.into_iter().next().unwrap()
}

fn kw(p: &ForeignPhoto) -> Vec<String> {
    p.keywords.iter().map(|k| k.join("|")).collect()
}

fn canon(p: &ForeignPhoto) -> Option<&str> {
    p.label.as_ref().map(|l| l.canonical.as_str())
}

#[test]
fn capture_one_xmp_attribute_element_and_ext_form() {
    let p = one(&data("c1-xmp/attr/P1000001.xmp"), SourceKind::CaptureOneXmp);
    assert_eq!((p.rating, canon(&p), p.flag), (Some(4), Some("orange"), None));
    assert_eq!(kw(&p), ["Natur|Wasser|Regen", "Ort|Garten"]);
    let p = one(&data("c1-xmp/elem/P1000002.xmp"), SourceKind::CaptureOneXmp);
    assert_eq!((p.rating, canon(&p)), (Some(2), Some("pink")));
    assert_eq!(p.label.as_ref().unwrap().native, "Rosa");
    assert_eq!(kw(&p), ["Pflanzen"]);
    let p = one(&data("c1-xmp/ext/P1000003.NEF.xmp"), SourceKind::CaptureOneXmp);
    assert_eq!((p.rating, p.flag, canon(&p)), (Some(0), Some(Flag::Reject), Some("orange")));
    assert!(p.path.ends_with("P1000003.NEF"));
}

#[test]
fn capture_one_xmp_urgency_only_without_label() {
    let tmp = tempfile::tempdir().unwrap();
    let text = fs::read_to_string(data("c1-xmp/elem/P1000002.xmp")).unwrap().replace("<xmp:Label>Rosa</xmp:Label>", "");
    let f = tmp.path().join("X.xmp");
    fs::write(&f, text).unwrap();
    let p = one(&f, SourceKind::CaptureOneXmp);
    assert_eq!(canon(&p), Some("pink"));
    assert_eq!(p.label.unwrap().native, "urgency:6");
    // the generic reader does not interpret Urgency
    assert_eq!(one(&f, SourceKind::GenericXmp).label, None);
}

#[test]
fn generic_xmp_folder_and_photo_matching() {
    let tmp = tempfile::tempdir().unwrap();
    fs::copy(data("c1-xmp/attr/P1000001.xmp"), tmp.path().join("P1000001.xmp")).unwrap();
    fs::write(tmp.path().join("P1000001.JPG"), b"").unwrap();
    fs::write(tmp.path().join("P1000001.ORF"), b"").unwrap();
    let import = read(tmp.path(), SourceKind::GenericXmp, &ReadOptions::default()).unwrap();
    assert_eq!(import.photos.len(), 1);
    assert!(import.photos[0].path.ends_with("P1000001.ORF"), "RAW wins over JPEG");
    assert!(import.photos[0].online);
}

#[test]
fn dxo_dop_master_copies_flags_and_decoy() {
    let p = one(&data("dxo/DSC_0001.NEF.dop"), SourceKind::DxoDop);
    assert_eq!((p.rating, p.flag, canon(&p)), (Some(3), None, Some("orange")));
    assert_eq!(kw(&p), ["Natur|Regen"]);
    let import = read(&data("dxo/DSC_0002.NEF.dop"), SourceKind::DxoDop, &ReadOptions { all_variants: true, ..Default::default() }).unwrap();
    let v: Vec<_> = import.photos.iter().map(|p| (p.rating, p.flag, canon(p).map(str::to_string), p.is_virtual_copy)).collect();
    assert_eq!(v, [(Some(5), Some(Flag::Pick), Some("pink".into()), false), (Some(1), Some(Flag::Reject), Some("blue".into()), true)]);
    assert_eq!(import.photos[0].collections[0].path, ["Beste"]);
    assert_ne!(import.photos[0].source_key, import.photos[1].source_key);
    let import = read(&data("dxo"), SourceKind::DxoDop, &ReadOptions::default()).unwrap();
    assert_eq!((import.photos.len(), import.skipped.other_variants), (2, 1));
    assert!(import.photos.iter().all(|p| !canon(p).is_some_and(|c| c == "red")), "HSL Label is no color label");
    assert!(import.source.version.as_deref().unwrap().contains("21.0"));
}

#[test]
fn dxo_xmp() {
    let p = one(&data("dxo/DSC_0001.xmp"), SourceKind::DxoXmp);
    assert_eq!((p.rating, canon(&p)), (Some(4), Some("orange")));
}

#[test]
fn nikon_mdat_sidecar_trailer_and_embedded() {
    let p = one(&data("nikon/NKSC_PARAM/synthetic.nef.nksc"), SourceKind::NikonSidecar);
    assert_eq!(p.rating, Some(1));
    let l = p.label.as_ref().unwrap();
    assert_eq!((l.native.as_str(), l.canonical.as_str(), l.name.as_deref()), ("7", "label-7", Some("purple")));
    assert!(p.path.ends_with("nikon/synthetic.nef"));
    assert!(p.online);
    // older nine: form, reject
    let p = one(&data("nikon/NKSC_PARAM/plain.nef.nksc"), SourceKind::NikonSidecar);
    assert_eq!((p.rating, p.flag, canon(&p)), (Some(0), Some(Flag::Reject), Some("label-5")));
    assert_eq!(p.label.unwrap().name.as_deref(), Some("cyan"));
    // the image: .nksc wins, every place listed
    let p = one(&data("nikon/synthetic.nef"), SourceKind::NikonEmbedded);
    assert_eq!((p.rating, canon(&p)), (Some(1), Some("label-7")));
    let places: Vec<_> = p.value_sources.iter().map(|s| (s.origin, s.rating, s.label.clone().flatten().map(|l| l.native))).collect();
    assert_eq!(places, [("nksc", Some(1), Some("7".into())), ("trailer", Some(5), Some("4".into())), ("embedded-xmp", Some(3), Some("2".into()))]);
    assert!(p.flag.is_none());
    let import = read(&data("nikon"), SourceKind::NikonEmbedded, &ReadOptions::default()).unwrap();
    assert_eq!(import.photos.len(), 2);
}

#[test]
fn nikon_trailer_and_ifd0_without_sidecar() {
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("synthetic.nef");
    fs::copy(data("nikon/synthetic.nef"), &f).unwrap();
    let p = one(&f, SourceKind::NikonEmbedded);
    assert_eq!((p.rating, canon(&p)), (Some(5), Some("label-4")));
    // cut off the trailer: the IFD0 XMP remains
    let bytes = fs::read(&f).unwrap();
    let cut = bytes.windows(9).position(|w| w == b"NIKON APP").unwrap();
    fs::write(&f, &bytes[..cut]).unwrap();
    let p = one(&f, SourceKind::NikonEmbedded);
    assert_eq!((p.rating, canon(&p)), (Some(3), Some("label-2")));
}

#[test]
fn detection() {
    let tmp = tempfile::tempdir().unwrap();
    let cat = common::build(tmp.path());
    let d = detect(&cat.package);
    assert_eq!((d[0].kind, d[0].confidence), (SourceKind::CaptureOneCatalog, Confidence::High));
    let d = detect(&tmp.path().join("c1"));
    assert!(d.iter().any(|x| x.kind == SourceKind::CaptureOneCatalog && x.path == cat.package));
    let kinds = |p: &Path| detect(p).into_iter().map(|d| (d.kind, d.confidence)).collect::<Vec<_>>();
    assert_eq!(kinds(&data("dxo/DSC_0001.NEF.dop")), [(SourceKind::DxoDop, Confidence::High)]);
    let x = kinds(&data("dxo/DSC_0001.xmp"));
    assert!(x.contains(&(SourceKind::DxoXmp, Confidence::High)) && x.contains(&(SourceKind::GenericXmp, Confidence::High)));
    assert!(kinds(&data("dxo")).iter().any(|k| *k == (SourceKind::DxoDop, Confidence::High)));
    assert_eq!(kinds(&data("nikon/NKSC_PARAM/synthetic.nef.nksc")), [(SourceKind::NikonSidecar, Confidence::High)]);
    assert_eq!(kinds(&data("nikon/synthetic.nef")), [(SourceKind::NikonEmbedded, Confidence::High)]);
    let n = detect(&data("nikon"));
    assert!(n.iter().any(|d| d.kind == SourceKind::NikonSidecar && d.count == 2));
    assert!(kinds(&data("c1-xmp/elem/P1000002.xmp")).contains(&(SourceKind::GenericXmp, Confidence::Medium)));
    assert!(detect(&tmp.path().join("missing")).is_empty());
}

/// Truncated and mutated copies of every fixture: readers must return errors or partial results, never panic.
#[test]
fn robustness_against_damaged_files() {
    let tmp = tempfile::tempdir().unwrap();
    let files = [
        ("c1-xmp/attr/P1000001.xmp", SourceKind::CaptureOneXmp),
        ("c1-xmp/elem/P1000002.xmp", SourceKind::GenericXmp),
        ("dxo/DSC_0002.NEF.dop", SourceKind::DxoDop),
        ("nikon/NKSC_PARAM/synthetic.nef.nksc", SourceKind::NikonSidecar),
        ("nikon/synthetic.nef", SourceKind::NikonEmbedded),
    ];
    let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut runs = 0;
    for (rel, kind) in files {
        let bytes = fs::read(data(rel)).unwrap();
        let name = Path::new(rel).file_name().unwrap();
        let target = tmp.path().join(name);
        for cut in (0..bytes.len()).step_by((bytes.len() / 60).max(1)) {
            fs::write(&target, &bytes[..cut]).unwrap();
            let _ = read(&target, kind, &ReadOptions::default());
            let _ = detect(&target);
            runs += 1;
        }
        for _ in 0..300 {
            let mut b = bytes.clone();
            for _ in 0..(1 + rnd() % 8) {
                let i = (rnd() as usize) % b.len();
                b[i] = rnd() as u8;
            }
            fs::write(&target, &b).unwrap();
            let _ = read(&target, kind, &ReadOptions::default());
            runs += 1;
        }
        fs::remove_file(&target).unwrap();
    }
    assert!(runs > 1500);
}

#[test]
fn oversized_and_missing_files_are_errors() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(read(&tmp.path().join("nope.dop"), SourceKind::DxoDop, &ReadOptions::default()).is_err());
    let big = tmp.path().join("big.xmp");
    let f = fs::File::create(&big).unwrap();
    f.set_len(17 * 1024 * 1024).unwrap();
    assert!(matches!(read(&big, SourceKind::GenericXmp, &ReadOptions::default()), Err(foreign_catalog::Error::TooLarge { .. })));
    // in a folder, a bad file is skipped and counted
    fs::copy(data("c1-xmp/attr/P1000001.xmp"), tmp.path().join("ok.xmp")).unwrap();
    let import = read(tmp.path(), SourceKind::GenericXmp, &ReadOptions::default()).unwrap();
    assert_eq!((import.photos.len(), import.skipped.unreadable_files), (1, 1));
}
