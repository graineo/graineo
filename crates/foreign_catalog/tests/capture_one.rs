mod common;

use foreign_catalog::{read, CollectionKind, Error, ForeignScan, Program, ReadOptions, SourceKind, Storage, WarningCode};
use std::collections::BTreeMap;
use std::fs;
use std::time::Instant;

fn all() -> ReadOptions {
    ReadOptions { all_variants: true, ..Default::default() }
}

#[test]
fn reads_every_value_of_the_fixture_catalog() {
    let tmp = tempfile::tempdir().unwrap();
    let cat = common::build(tmp.path());
    let import = read(&cat.package, SourceKind::CaptureOneCatalog, &all()).unwrap();
    assert_eq!(import.source.program, Program::CaptureOne);
    assert_eq!(import.source.catalog_id.as_deref(), Some("DOC-UUID"));
    assert!(import.source.version.as_deref().unwrap().contains("1621"));
    assert_eq!(import.photos.len(), cat.expected.len());
    assert_eq!(import.skipped.trashed, 1);
    for (p, e) in import.photos.iter().zip(&cat.expected) {
        assert_eq!(p.file_name, e.file, "image {}", e.image);
        assert_eq!(p.source_key, format!("DOC-UUID/VAR-{}-{}", e.image, e.variant));
        assert_eq!(p.variant_index, Some(e.variant as u32));
        assert_eq!(p.is_virtual_copy, e.variant > 0);
        assert_eq!(p.rating, Some(e.rating), "image {} (decoy on default layer must not win)", e.image);
        assert_eq!(p.flag, None);
        let want = foreign_catalog::label::CAPTURE_ONE_INDEX[e.color as usize];
        assert_eq!(p.label.as_ref().map(|l| l.canonical.as_str()).unwrap_or(""), want);
        if let Some(l) = &p.label {
            assert_eq!(l.native, e.color.to_string());
        }
        assert_eq!(p.keywords, e.keywords);
        assert_eq!(p.capture_time.map(|t| t.local_seconds), e.capture);
        assert_eq!(p.title.as_deref(), Some(format!("Titel {}", e.image).as_str()));
        match e.location {
            1 => {
                assert_eq!(p.storage, Storage::Managed);
                assert!(p.online && p.path.starts_with(cat.package.join("Originals")));
            }
            2 | 3 => {
                assert_eq!(p.storage, Storage::Referenced);
                assert!(p.online, "{}", p.path.display());
                assert!(p.path.ends_with(format!("referenced/Shoot A/{}", e.file)));
            }
            _ => {
                assert!(!p.online);
                assert_eq!(p.path.to_string_lossy(), format!("D:\\Fotos\\2019\\{}", e.file));
            }
        }
    }
    // all colors 0..7 appear
    let mut colors: Vec<i64> = cat.expected.iter().map(|e| e.color).collect();
    colors.sort();
    colors.dedup();
    assert_eq!(colors, (0..8).collect::<Vec<_>>());
}

#[test]
fn collections_old_rules_and_system_parts() {
    let tmp = tempfile::tempdir().unwrap();
    let cat = common::build(tmp.path());
    let import = read(&cat.db, SourceKind::CaptureOneCatalog, &all()).unwrap();
    let paths: Vec<(String, CollectionKind)> = import.collections.iter().map(|c| (c.path.join("/"), c.kind)).collect();
    assert_eq!(paths, [("Fünf Sterne".into(), CollectionKind::Smart), ("Reisen/2026/Garten".into(), CollectionKind::Album), ("Reisen/Beste".into(), CollectionKind::Album)]);
    assert!(import.collections[0].rule.as_deref().unwrap().contains("IB_I_BASIC_RATING"));
    assert_eq!(import.skipped.collections, 1, "album below a system collection");
    let mut members: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for p in &import.photos {
        for c in &p.collections {
            members.entry(c.path.join("/")).or_default().push(format!("{}#v{}", p.file_name, p.variant_index.unwrap()));
        }
    }
    assert_eq!(members["Reisen/2026/Garten"], ["P1000001.ORF#v0", "P1000002.ORF#v0", "DSC_0003.NEF#v0", "P1000013.ORF#v0", "P1000014.ORF#v0"]);
    assert_eq!(members["Reisen/Beste"], ["P1000004.ORF#v0", "P1000004.ORF#v1", "DSC_0009.NEF#v0", "P1000020.ORF#v0"]);
}

#[test]
fn only_the_selected_variant_by_default() {
    let tmp = tempfile::tempdir().unwrap();
    let cat = common::build(tmp.path());
    let import = read(&cat.package, SourceKind::CaptureOneCatalog, &ReadOptions::default()).unwrap();
    assert_eq!(import.photos.len(), 29);
    assert_eq!(import.skipped.other_variants, 2);
    assert!(import.photos.iter().all(|p| p.variant_index == Some(0)));
    let scan = ForeignScan::of(&import);
    assert_eq!((scan.photos, scan.managed, scan.referenced, scan.offline, scan.trashed_skipped), (29, 12, 17, 2, 1));
    assert_eq!(scan.ratings.iter().sum::<usize>(), 29);
    assert_eq!(scan.labels.len(), 7);
    assert_eq!(scan.albums, 2);
    assert_eq!(scan.smart_albums, 1);
    assert_eq!(scan.keywords, 3);
}

#[test]
fn old_catalog_members_via_stacks() {
    let tmp = tempfile::tempdir().unwrap();
    let db = common::build_c11(tmp.path());
    let import = read(&db, SourceKind::CaptureOneCatalog, &ReadOptions::default()).unwrap();
    assert_eq!(import.photos.len(), 5);
    let of = |name: &str| import.photos.iter().find(|p| p.file_name == name).unwrap().collections.iter().map(|c| c.path.join("|")).collect::<Vec<_>>();
    assert_eq!(of("IMG_0001.CR2"), ["Urlaub|Strand"]);
    assert_eq!(of("IMG_0002.CR2"), ["Urlaub|Strand"]);
    assert_eq!(of("IMG_0004.CR2"), ["Urlaub"]);
    assert!(of("IMG_0003.CR2").is_empty());
    assert!(import.photos.iter().all(|p| p.rating.is_none()));
    assert!(import.warnings.iter().any(|w| w.code == WarningCode::SchemaGap));
    assert!(cfg!(windows) || import.photos[0].path.starts_with("/Volumes/Archiv/Fotos/2018"));
}

#[test]
fn refuses_a_catalog_being_written_and_warns_on_writelock() {
    let tmp = tempfile::tempdir().unwrap();
    let cat = common::build(tmp.path());
    let journal = cat.package.join("Test.cocatalogdb-journal");
    fs::write(&journal, b"x").unwrap();
    assert!(matches!(read(&cat.package, SourceKind::CaptureOneCatalog, &ReadOptions::default()), Err(Error::CatalogBusy { .. })));
    fs::write(&journal, b"").unwrap(); // empty journal = no transaction
    fs::write(cat.package.join("writelock"), b"").unwrap();
    let import = read(&cat.package, SourceKind::CaptureOneCatalog, &ReadOptions::default()).unwrap();
    assert!(import.warnings.iter().any(|w| w.code == WarningCode::CatalogMayBeOpen));
}

#[test]
fn never_writes_the_catalog() {
    let tmp = tempfile::tempdir().unwrap();
    let cat = common::build(tmp.path());
    let before = fs::read(&cat.db).unwrap();
    let mtime = fs::metadata(&cat.db).unwrap().modified().unwrap();
    read(&cat.package, SourceKind::CaptureOneCatalog, &ReadOptions::default()).unwrap();
    assert_eq!(fs::read(&cat.db).unwrap(), before);
    assert_eq!(fs::metadata(&cat.db).unwrap().modified().unwrap(), mtime);
    let names: Vec<_> = fs::read_dir(&cat.package).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(names.len(), 2, "no journal or snapshot left in the package: {names:?}");
}

#[test]
fn hostile_and_broken_catalogs_give_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let cat = common::build(tmp.path());
    let bytes = fs::read(&cat.db).unwrap();
    // truncated copies at several lengths, and garbage
    for (n, len) in [0usize, 10, 100, 1024, 4096, bytes.len() / 2].into_iter().enumerate() {
        let p = tmp.path().join(format!("cut{n}.cocatalogdb"));
        fs::write(&p, &bytes[..len.min(bytes.len())]).unwrap();
        let _ = read(&p, SourceKind::CaptureOneCatalog, &ReadOptions::default()); // no panic
    }
    let p = tmp.path().join("junk.cocatalogdb");
    fs::write(&p, b"this is not sqlite at all, just text that is long enough....................................................").unwrap();
    assert!(read(&p, SourceKind::CaptureOneCatalog, &ReadOptions::default()).is_err());
    // missing tables, wrong types, cycles, absolute paths, huge keyword field
    let c = rusqlite::Connection::open(&cat.db).unwrap();
    c.execute_batch(
        "UPDATE ZCOLLECTION SET ZPARENT = 9 WHERE Z_PK = 6;
         UPDATE ZCOLLECTION SET ZPARENT = 8 WHERE Z_PK = 7;
         UPDATE ZIMAGE SET ZIMAGEFILENAME = '/etc/passwd' WHERE Z_PK = 2;
         UPDATE ZIMAGE SET ZIMAGELOCATION = 'text' WHERE Z_PK = 3;
         UPDATE ZIMAGE SET ZEXP_DATE = 'yesterday' WHERE Z_PK = 4;
         UPDATE ZVARIANTMETADATA SET ZBASIC_RATING = 99, ZCOLOR_TAG_INDEX = -3 WHERE Z_PK = 1;
         UPDATE ZVARIANTMETADATA SET ZBASIC_RATING = 'x' WHERE Z_PK = 3;
         DROP TABLE ZVARIANTINCOLLECTION;",
    )
    .unwrap();
    let huge: String = (0..50_000).map(|i| format!("k{i}||{i}")).collect::<Vec<_>>().join(",");
    c.execute("UPDATE ZVARIANTMETADATA SET ZCONTENT_KEYWORDS = ? WHERE Z_PK = 5", [huge]).unwrap();
    drop(c);
    let import = read(&cat.package, SourceKind::CaptureOneCatalog, &ReadOptions::default()).unwrap();
    let codes: Vec<_> = import.warnings.iter().map(|w| w.code).collect();
    for code in [WarningCode::BadPath, WarningCode::ValueOutOfRange, WarningCode::Truncated] {
        assert!(codes.contains(&code), "{code:?} in {codes:?}");
    }
    assert_eq!(import.photos[0].rating, Some(5));
    assert!(import.collections.iter().all(|c| c.path.len() < 64));
    let c = rusqlite::Connection::open(&cat.db).unwrap();
    c.execute_batch("DROP TABLE ZPATHLOCATION;").unwrap();
    drop(c);
    assert!(matches!(read(&cat.package, SourceKind::CaptureOneCatalog, &ReadOptions::default()), Err(Error::MissingSchema { .. })));
    let c = rusqlite::Connection::open(&cat.db).unwrap();
    c.execute_batch("DROP TABLE ZIMAGE;").unwrap();
    drop(c);
    assert!(matches!(read(&cat.package, SourceKind::CaptureOneCatalog, &ReadOptions::default()), Err(Error::NotRecognized { .. })));
}

#[test]
fn large_catalog_scan_is_fast() {
    let tmp = tempfile::tempdir().unwrap();
    let db = common::build_large(tmp.path(), 46_000);
    let t = Instant::now();
    let import = read(&db, SourceKind::CaptureOneCatalog, &all()).unwrap();
    let scan = ForeignScan::of(&import);
    let secs = t.elapsed().as_secs_f64();
    eprintln!("large catalog: {} variants read and summarized in {secs:.2} s", scan.photos);
    assert_eq!(scan.photos, 46_000 + 4_600);
    assert!(secs < 10.0, "{secs} s");
}
