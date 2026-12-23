//! "Hinzufügen" (add in place) in every situation a user meets: whatever photos or folders are chosen come into the
//! library, nothing else does, and a sync afterwards neither takes in more nor marks anything missing. Root folders
//! are an internal detail: nothing is ever refused because of one above or below. One test per case of the matrix
//! (A–J); drag and drop, "Zur Bibliothek hinzufügen" of a viewed folder and the import window all end in
//! [`run_import`] with these options.

use super::*;

struct Lab {
    dir: PathBuf,
    db: PathBuf,
}

impl Lab {
    fn new(name: &str) -> Lab {
        let dir = std::env::temp_dir().join(format!("graineo-in-place-{name}-{}-{}", std::process::id(), crate::now()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("library.sqlite");
        Lab { dir, db }
    }

    fn db(&self) -> Db {
        Db::open(&self.db).unwrap()
    }

    /// Small photos `names` in `rel` (created with their folder).
    fn photos(&self, rel: &str, names: &[&str]) -> PathBuf {
        let d = self.dir.join(rel);
        std::fs::create_dir_all(&d).unwrap();
        for (i, n) in names.iter().enumerate() {
            let seed = (rel.len() * 7 + i * 13 + n.len()) as u8;
            image::RgbImage::from_pixel(24 + i as u32, 16, image::Rgb([seed, 90, 40])).save(d.join(n)).unwrap();
        }
        d
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    /// "Hinzufügen" with a new collection: the candidates of the folders `scan`, `source`, chosen folders, chosen photos.
    fn add(&self, scan: &[&str], source: &str, folders: &[&str], files: Option<&[&str]>) -> Outcome {
        let db = self.db();
        let k: Vec<Candidate> = scan.iter().flat_map(|r| super::scan(&db, &self.p(r))).collect();
        let opt = Options {
            mode: Mode::InPlace,
            source: Some(self.p(source)),
            collection: CollectionTarget::New("Testfotos allgemein".into()),
            folders: Some(folders.iter().map(|r| self.p(r)).collect()),
            files: files.map(|f| f.iter().map(|r| self.p(r)).collect()),
            ..Default::default()
        };
        let open = || Db::open(&self.db).map_err(|e| e.to_string());
        let e = run_import(&open, &k, &opt, &|_| Ok(()), &AtomicBool::new(false), &|_| {});
        assert!(e.catalog_error.is_none(), "{e:?}");
        e
    }

    /// Library entries below the lab, relative, with their state (0 = present).
    fn entries(&self) -> Vec<(String, i64)> {
        let db = self.db();
        let mut st = db.conn.prepare("SELECT s.path || o.path || d.name, d.status FROM file d JOIN folder o ON o.id = d.folder JOIN root_folder s ON s.id = o.root").unwrap();
        let base = format!("{}/", self.dir.to_string_lossy());
        let mut v: Vec<(String, i64)> = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).map(|(p, s)| (p.strip_prefix(&base).unwrap_or(&p).to_string(), s)).collect();
        v.sort();
        v
    }

    fn names(&self) -> Vec<String> {
        self.entries().into_iter().map(|(p, _)| p).collect()
    }

    /// A full sync (and the files `later` appearing first, in `rel`): the library stays exactly `want`, all present.
    fn sync_keeps(&self, later: &[(&str, &str)], want: &[&str]) {
        for (rel, n) in later {
            self.photos(rel, &[n]);
        }
        crate::reconcile::reconcile(&self.db(), None, &|_| {}).unwrap();
        let mut want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
        want.sort();
        assert_eq!(self.names(), want, "after the sync");
        assert!(self.entries().iter().all(|(_, s)| *s == 0), "nothing missing: {:?}", self.entries());
    }

    fn collection(e: &Outcome) -> Option<usize> {
        e.collection.as_ref().filter(|(n, _)| n == "Testfotos allgemein").map(|(_, m)| *m)
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A: single photos of a folder with nothing of it in the library: the folder becomes a partly added root folder.
#[test]
fn a_single_photos_of_a_new_folder() {
    let l = Lab::new("a");
    l.photos("F", &["a.png", "b.png", "c.png"]);
    l.photos("F/sub", &["s.png"]);
    let e = l.add(&["F"], "F", &["F"], Some(&["F/a.png", "F/c.png"]));
    assert_eq!((e.added, e.images.len(), Lab::collection(&e)), (2, 2, Some(2)));
    assert_eq!(l.names(), ["F/a.png", "F/c.png"]);
    l.sync_keeps(&[("F", "new.png"), ("F/sub", "t.png"), ("F/sub2", "u.png")], &["F/a.png", "F/c.png"]);
}

/// B (the user's case): photos directly in Downloads, a sibling folder below it is a root folder already. They come
/// in; the root folder below keeps its photos and edits; the sync takes in nothing else.
#[test]
fn b_photos_next_to_a_root_folder_below() {
    let l = Lab::new("b");
    l.photos("Downloads", &["p1.png", "p2.png", "p3.png"]);
    let inner = l.photos("Downloads/graineo testimages/hdr", &["h1.png", "h2.png"]);
    let (inner_id, h1) = {
        let db = l.db();
        let (id, _) = crate::reconcile::add_root(&db, &inner, &|_| {}).unwrap();
        let b = db.image_to_path(&inner.join("h1.png")).unwrap();
        db.conn.execute("UPDATE image SET stars = 4 WHERE id = ?1", [b]).unwrap();
        (id, b)
    };
    let e = l.add(&["Downloads"], "Downloads", &["Downloads"], Some(&["Downloads/p1.png", "Downloads/p3.png"]));
    assert_eq!((e.added, e.images.len(), Lab::collection(&e)), (2, 2, Some(2)), "{e:?}");
    let want = ["Downloads/graineo testimages/hdr/h1.png", "Downloads/graineo testimages/hdr/h2.png", "Downloads/p1.png", "Downloads/p3.png"];
    assert_eq!(l.names(), want);
    let db = l.db();
    assert_eq!(db.image_to_path(&inner.join("h1.png")), Some(h1), "same entry");
    assert_eq!(db.conn.query_row("SELECT stars FROM image WHERE id = ?1", [h1], |r| r.get::<_, i64>(0)).unwrap(), 4, "same edits");
    assert_eq!(db.root_to_path(&inner).map(|r| r.id), Some(inner_id));
    l.sync_keeps(&[("Downloads", "p9.png"), ("Downloads/other", "o.png")], &want);
    // the root folder below still takes in its own new photos
    l.sync_keeps(&[("Downloads/graineo testimages/hdr", "h3.png")], &[want[0], want[1], "Downloads/graineo testimages/hdr/h3.png", want[2], want[3]]);
}

/// C: photos of a folder in a full root folder: those in already only go into the collection; one removed from the
/// library earlier comes back.
#[test]
fn c_photos_in_a_full_root_folder() {
    let l = Lab::new("c");
    l.photos("P/F", &["x.png", "y.png", "z.png"]);
    {
        let db = l.db();
        crate::reconcile::add_root(&db, &l.p("P"), &|_| {}).unwrap();
        // x removed from the library earlier
        let (root, _) = crate::manage::root_and_rel(&db, &l.p("P")).unwrap();
        db.conn.execute("DELETE FROM file WHERE name = 'x.png'", []).unwrap();
        db.conn.execute("INSERT INTO excluded_path(root, rel, time) VALUES(?1, 'F/x.png', 0)", [root]).unwrap();
    }
    assert_eq!(l.names(), ["P/F/y.png", "P/F/z.png"]);
    let e = l.add(&["P/F"], "P/F", &["P/F"], Some(&["P/F/x.png", "P/F/y.png"]));
    assert_eq!((e.added, e.images.len(), Lab::collection(&e)), (1, 2, Some(2)), "{e:?}");
    l.sync_keeps(&[("P/F", "w.png")], &["P/F/w.png", "P/F/x.png", "P/F/y.png", "P/F/z.png"]);
}

/// D + E + J: a partly added root folder gets more photos, in its own folder and in a subfolder left out before;
/// one of them is in already (only the collection).
#[test]
fn d_e_j_more_photos_into_a_partly_added_folder() {
    let l = Lab::new("de");
    l.photos("F", &["a.png", "b.png", "c.png"]);
    l.photos("F/sub", &["s1.png", "s2.png"]);
    l.add(&["F"], "F", &["F"], Some(&["F/a.png"]));
    // E + J: a in already, b new
    let e = l.add(&["F"], "F", &["F"], Some(&["F/a.png", "F/b.png"]));
    assert_eq!((e.added, e.images.len(), Lab::collection(&e)), (1, 2, Some(2)), "{e:?}");
    // D: a photo of the subfolder
    let e = l.add(&["F/sub"], "F/sub", &["F/sub"], Some(&["F/sub/s2.png"]));
    assert_eq!((e.added, e.images.len()), (1, 1), "{e:?}");
    l.sync_keeps(&[("F", "n.png"), ("F/sub", "s3.png"), ("F/sub/deep", "d.png")], &["F/a.png", "F/b.png", "F/sub/s2.png"]);
}

/// F: a whole folder with one of its subfolders chosen, another subfolder is a root folder already: the chosen parts
/// come in, the root folder below stays its own (nothing twice), the subfolder not chosen stays out.
#[test]
fn f_whole_folder_with_a_root_folder_below() {
    let l = Lab::new("f");
    l.photos("F", &["f.png"]);
    l.photos("F/a", &["a.png"]);
    l.photos("F/b", &["b.png"]);
    let s = l.photos("F/S", &["s.png"]);
    let s_img = {
        let db = l.db();
        crate::reconcile::add_root(&db, &s, &|_| {}).unwrap();
        db.image_to_path(&s.join("s.png")).unwrap()
    };
    let e = l.add(&["F"], "F", &["F", "F/a"], None);
    assert_eq!(e.added, 2, "{e:?}");
    let want = ["F/S/s.png", "F/a/a.png", "F/f.png"];
    assert_eq!(l.names(), want);
    assert_eq!(l.db().image_to_path(&s.join("s.png")), Some(s_img));
    // a whole folder takes its new photos and new subfolders (folder model F1); the subfolder left out stays out
    l.sync_keeps(&[("F", "g.png"), ("F/b", "b2.png"), ("F/c", "c.png")], &["F/S/s.png", "F/a/a.png", "F/c/c.png", "F/f.png", "F/g.png"]);
}

/// G: a whole folder in a full root folder: in already, only the collection.
#[test]
fn g_whole_folder_in_a_full_root_folder() {
    let l = Lab::new("g");
    l.photos("P/F", &["x.png", "y.png"]);
    crate::reconcile::add_root(&l.db(), &l.p("P"), &|_| {}).unwrap();
    let e = l.add(&["P/F"], "P/F", &["P/F"], None);
    assert_eq!((e.added, e.images.len(), Lab::collection(&e)), (0, 2, Some(2)), "{e:?}");
    l.sync_keeps(&[], &["P/F/x.png", "P/F/y.png"]);
}

/// H: photos of several unrelated folders (dragged from a search): each folder for itself.
#[test]
fn h_photos_from_several_folders() {
    let l = Lab::new("h");
    l.photos("X", &["x1.png", "x2.png"]);
    l.photos("Y/deep", &["y1.png", "y2.png"]);
    l.photos("P", &["p.png"]);
    crate::reconcile::add_root(&l.db(), &l.p("P"), &|_| {}).unwrap();
    let e = l.add(&["X", "Y/deep", "P"], "X", &["X", "Y/deep", "P"], Some(&["X/x1.png", "Y/deep/y2.png", "P/p.png"]));
    assert_eq!((e.added, e.images.len(), Lab::collection(&e)), (2, 3, Some(3)), "{e:?}");
    l.sync_keeps(&[("X", "x3.png"), ("Y/deep", "y3.png"), ("Y", "top.png")], &["P/p.png", "X/x1.png", "Y/deep/y2.png"]);
}

/// I: the source given with a trailing separator; the root folder found by key.
#[test]
fn i_paths_with_trailing_separator() {
    let l = Lab::new("i");
    l.photos("F", &["a.png", "b.png"]);
    let db = l.db();
    let k = super::scan(&db, &l.p("F"));
    let src = PathBuf::from(format!("{}/", l.p("F").to_string_lossy()));
    let opt = Options { mode: Mode::InPlace, source: Some(src), folders: Some(vec![l.p("F")]), files: Some(vec![l.p("F/b.png")]), ..Default::default() };
    let open = || Db::open(&l.db).map_err(|e| e.to_string());
    let e = run_import(&open, &k, &opt, &|_| Ok(()), &AtomicBool::new(false), &|_| {});
    assert_eq!((e.added, e.catalog_error.clone()), (1, None), "{e:?}");
    assert!(db.root_to_path(&PathBuf::from(format!("{}/", l.p("F").to_string_lossy()))).is_some());
    l.sync_keeps(&[], &["F/b.png"]);
}

/// Copy and move: the target is just another folder. A target holding a root folder (the user's case: copied into
/// `Downloads/graineo testimages` with `hdr` below it in the library) or lying in one: exactly the copies come in, the
/// rest of the target stays out, the sync afterwards takes in nothing else.
#[test]
fn copy_into_a_target_holding_a_root_folder() {
    let l = Lab::new("copy");
    l.photos("card/DCIM", &["c1.png", "c2.png"]);
    l.photos("T", &["other.png"]);
    let inner = l.photos("T/hdr", &["h.png"]);
    crate::reconcile::add_root(&l.db(), &inner, &|_| {}).unwrap();
    for (mode, by_date) in [(Mode::CopyFiles, false), (Mode::CopyFiles, true)] {
        let db = l.db();
        let card = if by_date { l.photos("card2", &["d1.png", "d2.png"]) } else { l.p("card") };
        let k = super::scan(&db, &card);
        let target = l.p(if by_date { "T2" } else { "T" });
        if by_date {
            l.photos("T2", &["x.png"]);
            l.photos("T2/sub", &["y.png"]);
            crate::reconcile::add_root(&db, &l.p("T2/sub"), &|_| {}).unwrap();
        }
        let opt = Options { mode, target: Some(target.clone()), by_date, collection: CollectionTarget::New(format!("K{by_date}")), ..Default::default() };
        let open = || Db::open(&l.db).map_err(|e| e.to_string());
        let e = run_import(&open, &k, &opt, &|_| Ok(()), &AtomicBool::new(false), &|_| {});
        assert!(e.catalog_error.is_none(), "{e:?}");
        assert_eq!((e.added, e.images.len(), e.collection.as_ref().map(|c| c.1)), (2, 2, Some(2)), "{e:?}");
    }
    let names = l.names();
    assert!(names.contains(&"T/c1.png".to_string()) && names.contains(&"T/c2.png".to_string()), "{names:?}");
    assert!(!names.iter().any(|n| n.ends_with("other.png") || n.ends_with("x.png")), "the rest of the target stays out: {names:?}");
    assert_eq!(names.iter().filter(|n| n.starts_with("T2/") && (n.ends_with("d1.png") || n.ends_with("d2.png"))).count(), 2, "{names:?}");
    let want: Vec<&str> = names.iter().map(String::as_str).collect();
    l.sync_keeps(&[("T", "late.png")], &want);
}

/// Copy by date: the default pattern keeps the old layout `YYYY/YYYY-MM-DD`, another pattern lays the copies out as it
/// says (relative to the target, cleaned).
#[test]
fn copy_by_date_follows_the_folder_pattern() {
    for (i, pattern) in ["", "{YYYY}/{MM} {MMM}/../x:y"].into_iter().enumerate() {
        // a lab each: the photos of the helper have the same content (a second one would be a duplicate)
        let l = Lab::new(&format!("pattern{i}"));
        let card = l.photos(&format!("card{i}"), &[&format!("p{i}.png")]);
        let db = l.db();
        let k = super::scan(&db, &card);
        assert_eq!(k.len(), 1);
        let tag = k[0].tag.clone();
        let target = l.p(&format!("T{i}"));
        std::fs::create_dir_all(&target).unwrap();
        let opt = Options { mode: Mode::CopyFiles, target: Some(target.clone()), by_date: true, folder_pattern: pattern.into(), ..Default::default() };
        let open = || Db::open(&l.db).map_err(|e| e.to_string());
        let e = run_import(&open, &k, &opt, &|_| Ok(()), &AtomicBool::new(false), &|_| {});
        assert!(e.catalog_error.is_none() && e.added == 1, "{e:?}");
        let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        let m: usize = tag[5..7].parse().unwrap();
        let want = if pattern.is_empty() {
            target.join(&tag[..4]).join(&tag).join(format!("p{i}.png"))
        } else {
            target.join(&tag[..4]).join(format!("{} {}", &tag[5..7], months[m - 1])).join("x_y").join(format!("p{i}.png"))
        };
        assert!(want.is_file(), "{want:?} missing: {:?}", l.names());
    }
}

/// Move: the originals go (here to a test bin), the copies are in the library and the collection.
#[test]
fn move_into_a_folder_of_the_library() {
    let l = Lab::new("move");
    l.photos("src", &["m1.png", "m2.png"]);
    l.photos("P/old", &["o.png"]);
    crate::reconcile::add_root(&l.db(), &l.p("P"), &|_| {}).unwrap();
    let k = super::scan(&l.db(), &l.p("src"));
    let opt = Options { mode: Mode::MoveFiles, target: Some(l.p("P/neu")), collection: CollectionTarget::New("M".into()), ..Default::default() };
    std::fs::create_dir_all(l.p("P/neu")).unwrap();
    let bin = l.p("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let dispose = |files: &[PathBuf]| -> Result<(), String> {
        for f in files {
            std::fs::rename(f, bin.join(f.file_name().unwrap())).map_err(|e| e.to_string())?;
        }
        Ok(())
    };
    let open = || Db::open(&l.db).map_err(|e| e.to_string());
    let e = run_import(&open, &k, &opt, &dispose, &AtomicBool::new(false), &|_| {});
    assert!(e.catalog_error.is_none(), "{e:?}");
    assert_eq!((e.added, e.collection.as_ref().map(|c| c.1)), (2, Some(2)), "{e:?}");
    assert!(!l.p("src/m1.png").exists() && bin.join("m1.png").exists());
    l.sync_keeps(&[], &["P/neu/m1.png", "P/neu/m2.png", "P/old/o.png"]);
}

/// Copy again what is in the library already: nothing is copied twice, but the photos still go into the collection
/// and get the keywords, rating and label chosen.
#[test]
fn duplicates_still_get_collection_keywords_and_rating() {
    let l = Lab::new("dups");
    l.photos("card", &["c1.png", "c2.png"]);
    let open = || Db::open(&l.db).map_err(|e| e.to_string());
    let copy = |name: &str| {
        let k = super::scan(&l.db(), &l.p("card"));
        let opt = Options { mode: Mode::CopyFiles, target: Some(l.p("T")), collection: CollectionTarget::New(name.into()), keywords: vec!["Urlaub".into()], stars: 3, label: 2, ..Default::default() };
        std::fs::create_dir_all(l.p("T")).unwrap();
        run_import(&open, &k, &opt, &|_| Ok(()), &AtomicBool::new(false), &|_| {})
    };
    let first = copy("Erste");
    assert_eq!((first.added, first.collection.as_ref().map(|c| c.1)), (2, Some(2)), "{first:?}");
    let again = copy("Zweite");
    assert!(again.catalog_error.is_none(), "{again:?}");
    assert_eq!((again.copy_file.copied, again.copy_file.duplicate), (0, 2), "{again:?}");
    assert_eq!(again.collection.as_ref().map(|c| c.1), Some(2), "both in the collection: {again:?}");
    // keywords on both (rating and label go through the app's store, see the window test)
    assert_eq!(again.keyword_images, 2, "{again:?}");
    assert_eq!(l.names().len(), 2, "nothing twice");
}

/// Only photos already in the library chosen ("In Sammlung übernehmen"): nothing is copied, no target is needed, the
/// photos go into the collection and get the keywords.
#[test]
fn only_photos_in_the_library_need_no_target() {
    let l = Lab::new("only-there");
    l.photos("card", &["c1.png", "c2.png"]);
    let open = || Db::open(&l.db).map_err(|e| e.to_string());
    let k = super::scan(&l.db(), &l.p("card"));
    std::fs::create_dir_all(l.p("T")).unwrap();
    let opt = Options { mode: Mode::CopyFiles, target: Some(l.p("T")), ..Default::default() };
    assert_eq!(run_import(&open, &k, &opt, &|_| Ok(()), &AtomicBool::new(false), &|_| {}).added, 2);
    let k: Vec<Candidate> = super::scan(&l.db(), &l.p("card")).into_iter().filter(|k| k.duplicate).collect();
    assert_eq!(k.len(), 2);
    let opt = Options { mode: Mode::CopyFiles, target: None, collection: CollectionTarget::New("X".into()), keywords: vec!["Reise".into()], overwrite_existing: true, ..Default::default() };
    let e = run_import(&open, &k, &opt, &|_| Ok(()), &AtomicBool::new(false), &|_| {});
    assert!(e.catalog_error.is_none(), "{e:?}");
    assert_eq!((e.added, e.copy_file.copied, e.copy_file.duplicate), (0, 0, 2), "{e:?}");
    assert_eq!(e.collection.as_ref().map(|c| c.1), Some(2), "{e:?}");
    assert_eq!(e.keyword_images, 2);
    assert_eq!(l.names().len(), 2, "nothing twice");
}

/// Files and a folder dropped from the Finder onto a collection: exactly these photos (the folder with its subfolders,
/// never a package or `node_modules`) come in and into the collection; the root folder already below keeps its photos
/// and goes into the collection too; a sync afterwards takes in nothing else.
#[test]
fn dropped_on_a_collection() {
    let l = Lab::new("drop");
    l.photos("Downloads/hdr", &["h1.png"]);
    l.add(&["Downloads/hdr"], "Downloads/hdr", &["Downloads/hdr"], None);
    l.photos("Downloads", &["a.png", "b.png", "c.png"]);
    l.photos("Downloads/Reise/tag2", &["r1.png"]);
    l.photos("Downloads/Reise/node_modules/x", &["n.png"]);
    l.photos("Downloads/Reise/Tool.app/Contents", &["i.png"]);
    let open = || Db::open(&l.db).map_err(|e| e.to_string());
    let e = add_dropped(&open, &[l.p("Downloads/a.png"), l.p("Downloads/b.png"), l.p("Downloads/Reise"), l.p("Downloads/hdr/h1.png")], CollectionTarget::New("Z".into()));
    assert!(e.catalog_error.is_none(), "{e:?}");
    assert_eq!(e.added, 3, "{e:?}");
    assert_eq!(e.collection.as_ref().map(|c| c.1), Some(4), "{e:?}");
    let want = ["Downloads/Reise/tag2/r1.png", "Downloads/a.png", "Downloads/b.png", "Downloads/hdr/h1.png"];
    assert_eq!(l.names(), want);
    l.sync_keeps(&[], &want);
}

/// graineo writes into a partly added folder itself (an export, the file of an HDR merge): the file is entered at once
/// (`export_link::take_in`), and a sync afterwards keeps it, while other new files there stay out.
#[test]
fn own_files_written_into_a_partly_added_folder_come_in() {
    let l = Lab::new("export");
    l.photos("F", &["a.png", "b.png"]);
    let e = l.add(&["F"], "F", &["F"], Some(&["F/a.png"]));
    let a = e.images[0];
    l.photos("F", &["a-export.png"]);
    let exp = crate::export_link::take_in(&l.db(), &l.p("F/a-export.png"), a).unwrap();
    assert!(exp.is_some(), "the export is entered");
    l.sync_keeps(&[("F", "stranger.png")], &["F/a-export.png", "F/a.png"]);
}

/// Root folders found by key whatever the separators (a root folder stored with Windows separators, a path with
/// backslashes or a trailing separator); case is folded on Windows only.
#[test]
fn root_folders_found_by_key() {
    let l = Lab::new("keys");
    let db = l.db();
    db.create_root(r"D:\Fotos\Reportage/", "Reportage", "own", None).unwrap();
    db.create_root("D:/Fotos/", "Fotos", "own", None).unwrap();
    let inner = |p: &str| db.root_to_path(Path::new(p)).map(|r| r.name);
    assert_eq!(inner(r"D:\Fotos\Reportage\2024").as_deref(), Some("Reportage"), "innermost, backslashes");
    assert_eq!(inner("D:/Fotos/Reportage/").as_deref(), Some("Reportage"), "trailing separator");
    assert_eq!(inner("D:/Fotos/Andere").as_deref(), Some("Fotos"));
    assert_eq!(inner("D:/FotosX").as_deref(), None, "a sibling with the same start is not inside");
    assert_eq!(inner(r"d:\fotos\reportage").is_some(), cfg!(windows), "case folded on Windows only");
}

/// A rebuild (from `roots.json`) keeps what was added in place: exactly the same entries, the fences hold.
#[test]
fn rebuild_keeps_partly_added_and_fenced_folders() {
    let l = Lab::new("rebuild");
    l.photos("Downloads", &["p1.png", "p2.png", "p3.png"]);
    l.photos("Downloads/Urlaub", &["u1.png"]);
    l.photos("Downloads/Anderes", &["x.png"]);
    let inner = l.photos("Downloads/tests/hdr", &["h.png"]);
    crate::reconcile::add_root(&l.db(), &inner, &|_| {}).unwrap();
    l.add(&["Downloads", "Downloads/Urlaub"], "Downloads", &["Downloads", "Downloads/Urlaub"], Some(&["Downloads/p2.png", "Downloads/Urlaub/u1.png"]));
    let before = l.names();
    crate::backup::write_roots(&l.db()).unwrap();
    let target = l.dir.join("library-rebuild.sqlite");
    crate::backup::rebuild(&target, &crate::backup::roots_file(&l.db), None, &|_| {}).unwrap();
    let db = Db::open(&target).unwrap();
    let mut st = db.conn.prepare("SELECT s.path || o.path || d.name FROM file d JOIN folder o ON o.id = d.folder JOIN root_folder s ON s.id = o.root").unwrap();
    let base = format!("{}/", l.dir.to_string_lossy());
    let mut after: Vec<String> = st.query_map([], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap().strip_prefix(&base).unwrap().to_string()).collect();
    after.sort();
    assert_eq!(after, before);
}

/// Every way the import window enters photos wakes the upkeep thread after the commit (shooting data, texts, search
/// index); without it the next timer round (5 minutes) reads them: "Hinzufügen" used to wake nobody.
#[test]
fn every_import_mode_wakes_the_upkeep_thread() {
    let l = Lab::new("wake");
    l.photos("in-place", &["a.png", "b.png"]);
    l.photos("card", &["c1.png", "c2.png"]);
    l.photos("T", &["x.png"]);
    let wakes = || crate::upkeep::WAKES.with(|n| n.get());
    let before = wakes();
    l.add(&["in-place"], "in-place", &["in-place"], None);
    assert!(wakes() > before, "Hinzufügen wakes the upkeep thread");
    let before = wakes();
    l.add(&["in-place"], "in-place", &["in-place"], None);
    assert!(wakes() > before, "also when nothing new came in (idempotent run)");
    let db = l.db();
    let k = super::scan(&db, &l.p("card"));
    let opt = Options { mode: Mode::CopyFiles, target: Some(l.p("T")), collection: CollectionTarget::Nothing, ..Default::default() };
    let open = || Db::open(&l.db).map_err(|e| e.to_string());
    let before = wakes();
    let e = run_import(&open, &k, &opt, &|_| Ok(()), &AtomicBool::new(false), &|_| {});
    assert!(e.catalog_error.is_none() && e.added == 2, "{e:?}");
    assert!(wakes() > before, "Kopieren wakes the upkeep thread");
}
