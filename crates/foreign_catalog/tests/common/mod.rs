//! Builds synthetic Capture One catalogs in a temp folder (same layout as the private fixture script): schema and
//! encodings follow public descriptions, every value is invented, no vendor file is involved.
#![allow(dead_code)]

use rusqlite::{params, Connection};
use std::fs;
use std::path::{Path, PathBuf};

pub const NO_DATE: i64 = -62_135_596_800;
pub const BASE_T: i64 = 1_773_480_000;

const SCHEMA: &str = "
CREATE TABLE ZENTITIES (Z_ENT INTEGER PRIMARY KEY, ZNAME VARCHAR);
CREATE TABLE ZVERSIONINFO (Z_PK INTEGER PRIMARY KEY, ZAUTHOR VARCHAR, ZVERSION INTEGER, ZCOMPATIBLEVERSION INTEGER);
CREATE TABLE ZDOCUMENTCONTENT (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZDOCUMENTUUID VARCHAR, ZROOTCOLLECTION INTEGER);
CREATE TABLE ZPATHLOCATION (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZISRELATIVE INTEGER, ZRELATIVEPATH VARCHAR,
    ZMACROOT VARCHAR, ZWINROOT VARCHAR, ZVOLUME VARCHAR);
CREATE TABLE ZIMAGE (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZIMAGELOCATION INTEGER, ZIMAGEFILENAME VARCHAR,
    ZDISPLAYNAME VARCHAR, ZIMAGEUUID VARCHAR, ZISTRASHED INTEGER, ZISINSIDECATALOG INTEGER, ZEXP_DATE FLOAT,
    ZIMPORTDATE FLOAT, ZCAMERA_MAKE VARCHAR, ZCAMERA_MODEL VARCHAR, ZCAMERA_LENS VARCHAR, ZWIDTH INTEGER, ZHEIGHT INTEGER,
    ZGPSLATITUDE VARCHAR, ZGPSLONGITUDE VARCHAR);
CREATE TABLE ZVARIANT (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZIMAGE INTEGER, ZINDEX INTEGER, ZVARIANTUUID VARCHAR,
    ZDEFAULTLAYER INTEGER, ZADJUSTMENTLAYER INTEGER, ZCOMBINEDSETTINGS INTEGER, ZLASTMETADATAMODIFICATIONDATE FLOAT);
CREATE TABLE ZVARIANTLAYER (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZVARIANT INTEGER);
CREATE TABLE ZVARIANTMETADATA (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZLAYER INTEGER, ZBASIC_RATING INTEGER,
    ZCOLOR_TAG_INDEX INTEGER, ZCONTENT_KEYWORDS VARCHAR, ZSTATUS_TITLE VARCHAR, ZCONTENT_DESCRIPTION VARCHAR);
CREATE TABLE ZKEYWORD (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZNAME VARCHAR, ZPARENT INTEGER, ZLEFT INTEGER, ZRIGHT INTEGER);
CREATE TABLE ZCOLLECTION (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZNAME VARCHAR, ZPARENT INTEGER,
    ZALLIMAGESCOLLECTION INTEGER, ZLASTIMPORTSCOLLECTION INTEGER, ZLASTCAPTURESCOLLECTION INTEGER,
    ZTRASHCOLLECTION INTEGER, ZFOLDERLOCATION INTEGER, ZSMARTCRITERIA VARCHAR, ZSORTORDER INTEGER);
CREATE TABLE ZIMAGEINCOLLECTION (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZIMAGE INTEGER, ZCOLLECTION INTEGER);
CREATE TABLE ZVARIANTINCOLLECTION (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZVARIANT INTEGER, ZCOLLECTION INTEGER);
";

/// Entity numbers deliberately unlike real catalogs.
pub const ENT: [(&str, i64); 12] = [
    ("CatalogFolderCollection", 3), ("ProjectCollection", 5), ("VirtualFolderCollection", 7), ("AlbumCollection", 11),
    ("SmartCollection", 13), ("TrashCollection", 17), ("Keyword", 19), ("Image", 23), ("Variant", 29),
    ("PathLocation", 31), ("VariantLayer", 37), ("VariantMetadata", 41),
];

pub fn ent(name: &str) -> i64 {
    ENT.iter().find(|(n, _)| *n == name).unwrap().1
}

pub fn keyword_field(paths: &[&str]) -> String {
    let mut seen: Vec<String> = Vec::new();
    for p in paths {
        let parts: Vec<&str> = p.split('|').collect();
        for i in 1..=parts.len() {
            let q = parts[..i].join("|");
            if !seen.contains(&q) {
                seen.push(q);
            }
        }
    }
    seen.iter().enumerate().map(|(n, q)| format!("{q}||{n}")).collect::<Vec<_>>().join(",")
}

pub const KW_SETS: [&[&str]; 4] = [&[], &["Natur|Wasser|Regen"], &["Natur|Pflanzen"], &["Ort|Garten", "Natur|Pflanzen"]];

/// Expected values of one variant.
#[derive(Debug, Clone)]
pub struct Expect {
    pub image: i64,
    pub variant: i64,
    pub file: String,
    pub location: i64,
    pub rating: u8,
    pub color: i64,
    pub keywords: Vec<Vec<String>>,
    pub capture: Option<i64>,
}

pub struct Catalog {
    pub root: PathBuf,
    pub package: PathBuf,
    pub db: PathBuf,
    pub expected: Vec<Expect>,
}

fn file_name(i: i64) -> String {
    if i % 3 != 0 { format!("P10000{i:02}.ORF") } else { format!("DSC_00{i:02}.NEF") }
}

/// The 30-image catalog of the fixture script.
pub fn build(dir: &Path) -> Catalog {
    let package = dir.join("c1").join("Test.cocatalog");
    let managed = package.join("Originals").join("2026").join("03").join("14").join("1");
    fs::create_dir_all(&managed).unwrap();
    let refd = dir.join("c1").join("referenced").join("Shoot A");
    fs::create_dir_all(&refd).unwrap();
    let db = package.join("Test.cocatalogdb");
    let c = Connection::open(&db).unwrap();
    c.execute_batch(SCHEMA).unwrap();
    for (n, e) in ENT {
        c.execute("INSERT INTO ZENTITIES VALUES (?,?)", params![e, n]).unwrap();
    }
    c.execute("INSERT INTO ZVERSIONINFO VALUES (1,'Capture One 21 (synthetic)',1400,1400),(2,'Capture One 16.3 (synthetic)',1621,1600)", []).unwrap();
    let refd_parent = refd.parent().unwrap().to_string_lossy().into_owned();
    let pl = ent("PathLocation");
    c.execute("INSERT INTO ZPATHLOCATION VALUES (1,?,1,'Originals\\2026\\03\\14\\1',NULL,NULL,NULL)", [pl]).unwrap();
    c.execute("INSERT INTO ZPATHLOCATION VALUES (2,?,0,'Shoot A',?,NULL,'Macintosh HD')", params![pl, refd_parent]).unwrap();
    c.execute("INSERT INTO ZPATHLOCATION VALUES (3,?,1,'..\\referenced\\Shoot A',NULL,NULL,NULL)", [pl]).unwrap();
    c.execute("INSERT INTO ZPATHLOCATION VALUES (4,?,0,'Fotos\\2019',NULL,'D:\\',NULL)", [pl]).unwrap();
    let mut expected = Vec::new();
    let (mut layer_pk, mut meta_pk, mut variant_pk) = (0i64, 0i64, 0i64);
    for i in 1..=30i64 {
        let name = file_name(i);
        let loc = if i <= 12 { 1 } else if i <= 22 { 2 } else if i <= 27 { 3 } else { 4 };
        let trashed = i == 30;
        match loc {
            1 => fs::write(managed.join(&name), b"").unwrap(),
            2 | 3 => fs::write(refd.join(&name), b"").unwrap(),
            _ => {}
        }
        let exp = if i == 29 { NO_DATE } else { BASE_T + i * 7 };
        c.execute(
            "INSERT INTO ZIMAGE VALUES (?,?,?,?,?,?,?,?,?,?,'Synthetic','Model X','50 mm',6000,4000,NULL,NULL)",
            params![i, ent("Image"), loc, name, name, format!("IMG-{i}"), trashed as i64, (loc == 1) as i64, exp as f64, (BASE_T + 86400) as f64],
        )
        .unwrap();
        let nvar = if i == 4 || i == 9 { 2 } else { 1 };
        for v in 0..nvar {
            variant_pk += 1;
            let mut ids = Vec::new();
            for _ in 0..3 {
                layer_pk += 1;
                c.execute("INSERT INTO ZVARIANTLAYER VALUES (?,?,?)", params![layer_pk, ent("VariantLayer"), variant_pk]).unwrap();
                ids.push(layer_pk);
            }
            let color = (i + v) % 8;
            let rating = (i + 2 * v) % 6;
            let kws = KW_SETS[((i + v) % 4) as usize];
            meta_pk += 1;
            c.execute("INSERT INTO ZVARIANTMETADATA VALUES (?,?,?,?,?,?,?,NULL)", params![meta_pk, ent("VariantMetadata"), ids[2], rating, color, keyword_field(kws), format!("Titel {i}")]).unwrap();
            meta_pk += 1;
            // decoy on the default layer, must not win
            c.execute("INSERT INTO ZVARIANTMETADATA VALUES (?,?,?,0,0,'',NULL,NULL)", params![meta_pk, ent("VariantMetadata"), ids[0]]).unwrap();
            c.execute(
                "INSERT INTO ZVARIANT VALUES (?,?,?,?,?,?,?,?,0)",
                params![variant_pk, ent("Variant"), i, v << 7, format!("VAR-{i}-{v}"), ids[0], ids[1], ids[2]],
            )
            .unwrap();
            if !trashed {
                let (k, _) = foreign_catalog::capture_one::keywords::parse(&keyword_field(kws));
                expected.push(Expect { image: i, variant: v, file: name.clone(), location: loc, rating: rating as u8, color, keywords: k, capture: (exp != NO_DATE).then_some(exp) });
            }
        }
    }
    let cols: [(i64, &str, &str, Option<i64>, [Option<i64>; 4], Option<&str>); 11] = [
        (1, "ProjectCollection", "Katalog", None, [Some(2), Some(3), Some(4), Some(5)], None),
        (2, "CatalogFolderCollection", "Alle Bilder", Some(1), [None; 4], None),
        (3, "VirtualFolderCollection", "Letzte Importe", Some(1), [None; 4], None),
        (4, "VirtualFolderCollection", "Letzte Aufnahmen", Some(1), [None; 4], None),
        (5, "TrashCollection", "Papierkorb", Some(1), [None; 4], None),
        (6, "ProjectCollection", "Reisen", Some(1), [None; 4], None),
        (7, "VirtualFolderCollection", "2026", Some(6), [None; 4], None),
        (8, "AlbumCollection", "Garten", Some(7), [None; 4], None),
        (9, "AlbumCollection", "Beste", Some(6), [None; 4], None),
        (10, "SmartCollection", "Fünf Sterne", Some(1), [None; 4], Some("<MatchOperator Kind=\"AND\"><Condition><Key>IB_I_BASIC_RATING</Key><Criterion>5</Criterion></Condition></MatchOperator>")),
        (11, "AlbumCollection", "Import Ordnerliste", Some(3), [None; 4], None),
    ];
    for (pk, e, name, parent, sys, rule) in cols {
        c.execute("INSERT INTO ZCOLLECTION VALUES (?,?,?,?,?,?,?,?,NULL,?,0)", params![pk, ent(e), name, parent, sys[0], sys[1], sys[2], sys[3], rule]).unwrap();
    }
    c.execute("INSERT INTO ZDOCUMENTCONTENT VALUES (1,0,'DOC-UUID',1)", []).unwrap();
    let mut pk = 0;
    for (img, col) in [(1, 8), (2, 8), (3, 8), (13, 8), (14, 8), (4, 9), (9, 9), (20, 9), (5, 11)] {
        pk += 1;
        c.execute("INSERT INTO ZIMAGEINCOLLECTION VALUES (?,0,?,?)", params![pk, img, col]).unwrap();
    }
    let v2: i64 = c.query_row("SELECT Z_PK FROM ZVARIANT WHERE ZIMAGE=4 AND ZINDEX=128", [], |r| r.get(0)).unwrap();
    c.execute("INSERT INTO ZVARIANTINCOLLECTION VALUES (1,0,?,9)", [v2]).unwrap();
    c.execute_batch("PRAGMA journal_mode=DELETE").unwrap();
    drop(c);
    Catalog { root: dir.to_path_buf(), package, db, expected }
}

/// C1 11 form: membership through ZSTACK / ZSTACKIMAGELINK, no ZENTITIES, no variants.
pub fn build_c11(dir: &Path) -> PathBuf {
    let d = dir.join("c11");
    fs::create_dir_all(&d).unwrap();
    let db = d.join("C1ProCat.cocatalogdb");
    let c = Connection::open(&db).unwrap();
    c.execute_batch(
        "CREATE TABLE ZPATHLOCATION (Z_PK INTEGER PRIMARY KEY, ZRELATIVEPATH VARCHAR, ZISRELATIVE INTEGER, ZMACROOT VARCHAR, ZWINROOT VARCHAR);
         CREATE TABLE ZIMAGE (Z_PK INTEGER PRIMARY KEY, ZIMAGELOCATION INTEGER, ZIMAGEFILENAME VARCHAR);
         CREATE TABLE ZCOLLECTION (Z_PK INTEGER PRIMARY KEY, Z_ENT INTEGER, ZNAME VARCHAR, ZPARENT INTEGER);
         CREATE TABLE ZSTACK (Z_PK INTEGER PRIMARY KEY, ZCOLLECTION INTEGER);
         CREATE TABLE ZSTACKIMAGELINK (Z_PK INTEGER PRIMARY KEY, ZSTACK INTEGER, ZIMAGE INTEGER);
         INSERT INTO ZPATHLOCATION VALUES (1, 'Fotos\\2018', 0, '/Volumes/Archiv', 'E:\\');
         INSERT INTO ZCOLLECTION VALUES (1,1,'root',NULL),(2,2,'Urlaub',1),(3,2,'Strand',2);
         INSERT INTO ZSTACK VALUES (1,3),(2,3),(3,2);
         INSERT INTO ZSTACKIMAGELINK VALUES (1,1,1),(2,2,2),(3,3,4);",
    )
    .unwrap();
    for i in 1..=5 {
        c.execute("INSERT INTO ZIMAGE VALUES (?,1,?)", params![i, format!("IMG_{i:04}.CR2")]).unwrap();
    }
    db
}

/// A large catalog: `images` images with one variant each plus every tenth with a second one, all referenced.
pub fn build_large(dir: &Path, images: i64) -> PathBuf {
    let db = dir.join("Large.cocatalogdb");
    let mut c = Connection::open(&db).unwrap();
    c.execute_batch(SCHEMA).unwrap();
    for (n, e) in ENT {
        c.execute("INSERT INTO ZENTITIES VALUES (?,?)", params![e, n]).unwrap();
    }
    c.execute("INSERT INTO ZDOCUMENTCONTENT VALUES (1,0,'BIG',NULL)", []).unwrap();
    c.execute("INSERT INTO ZPATHLOCATION VALUES (1,31,0,'Fotos',?,NULL,NULL)", [dir.join("nowhere").to_string_lossy()]).unwrap();
    let tx = c.transaction().unwrap();
    {
        let mut img = tx.prepare("INSERT INTO ZIMAGE (Z_PK, Z_ENT, ZIMAGELOCATION, ZIMAGEFILENAME, ZIMAGEUUID, ZISTRASHED, ZEXP_DATE) VALUES (?,23,1,?,?,0,?)").unwrap();
        let mut var = tx.prepare("INSERT INTO ZVARIANT VALUES (?,29,?,?,?,?,?,?,0)").unwrap();
        let mut meta = tx.prepare("INSERT INTO ZVARIANTMETADATA VALUES (?,41,?,?,?,?,NULL,NULL)").unwrap();
        let (mut vpk, mut lpk) = (0i64, 0i64);
        for i in 1..=images {
            img.execute(params![i, format!("IMG_{i:06}.CR3"), format!("U{i}"), (BASE_T + i) as f64]).unwrap();
            for v in 0..(if i % 10 == 0 { 2 } else { 1 }) {
                vpk += 1;
                let l = lpk + 1;
                lpk += 3;
                var.execute(params![vpk, i, v << 7, format!("V{vpk}"), l, l + 1, l + 2]).unwrap();
                meta.execute(params![vpk, l + 2, i % 6, i % 8, "Natur||0,Natur|Wasser||1,Ort||2"]).unwrap();
            }
        }
    }
    tx.commit().unwrap();
    db
}
