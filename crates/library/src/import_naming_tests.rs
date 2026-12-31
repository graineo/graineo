//! New file names in the import service: pairs, sidecars, second copy, taken names, every crash point, and the same
//! card once more.

use super::*;

const PATTERN: &str = "Trip_{n:3}";

fn named(fx: &Fx, mode: Mode) -> Order {
    let mut o = fx.order(mode, true);
    o.options.name_pattern = PATTERN.into();
    o.options.name_start = 5;
    o
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = Fx::files(dir).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

/// What the fixture's card becomes: one name per photo, `006` taken by a photo in the target, `007` by one in the
/// folder of the second copy.
fn prepared(name: &str) -> Fx {
    let fx = fixture(name);
    std::fs::write(fx.target.join("trip_006.png"), b"foreign").unwrap();
    std::fs::create_dir_all(&fx.backup).unwrap();
    std::fs::write(fx.backup.join("Trip_007.jpg"), content(77, 6000)).unwrap();
    // a copy an earlier, interrupted run left there: the photo's own
    std::fs::write(fx.target.join("Trip_005.CR3"), content(1, 9000)).unwrap();
    fx
}

fn check_names(fx: &Fx) {
    let new = ["Trip_005.CR3", "Trip_005.JPG", "Trip_005.xmp", "Trip_006-1.JPG", "Trip_007-1.JPG", "Trip_008.JPG"];
    let with = |more: &str| {
        let mut v: Vec<String> = new.iter().map(|s| s.to_string()).chain(more.split(' ').map(str::to_string)).collect();
        v.sort();
        v
    };
    assert_eq!(names(&fx.target), with("C.JPG trip_006.png"));
    assert_eq!(names(&fx.backup), with("Trip_007.jpg"));
    for (orig, copy) in [("A.CR3", new[0]), ("A.JPG", new[1]), ("A.xmp", new[2]), ("B.JPG", new[3]), ("C.JPG", new[4]), ("D.JPG", new[5])] {
        let want = &fx.originals.iter().find(|(p, _)| p.ends_with(orig)).unwrap().1;
        for d in [&fx.target, &fx.backup] {
            assert_eq!(&std::fs::read(d.join(copy)).unwrap(), want, "{orig} → {copy}");
        }
    }
    let db = fx.db();
    let n: i64 = db.conn.query_row("SELECT count(*) FROM file WHERE name LIKE 'Trip_00%' AND status = 0 AND format <> 'PNG'", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 5);
}

#[test]
fn every_crash_point_gives_the_same_names() {
    for mode in [Mode::CopyFiles, Mode::MoveFiles] {
        let mut k = 0;
        loop {
            let fx = prepared(&format!("names-{k}"));
            let s = Service::start(fx.config(Hooks { die_before_line: Some(k), ..Default::default() }));
            let id = s.enqueue(named(&fx, mode)).unwrap();
            wait_end(&s, &id, 30);
            s.stop();
            let s = Service::start(fx.config(Hooks::default()));
            let open = match s.snapshot().orders.iter().find(|o| o.id == id).map(|o| o.status.clone()) {
                Some(Status::Halted(Halt::Crash)) => {
                    s.resume(&id);
                    true
                }
                Some(_) => true,
                None => false,
            };
            if open {
                assert_eq!(wait_end(&s, &id, 30), Status::Finished, "{mode:?} {k}");
            }
            s.stop();
            check_names(&fx);
            if !open {
                assert!(k > 4, "crash points: {k}");
                break;
            }
            k += 1;
        }
    }
}

#[test]
fn the_same_card_again_is_known() {
    let fx = prepared("names-again");
    let s = Service::start(fx.config(Hooks::default()));
    let id = s.enqueue(named(&fx, Mode::CopyFiles)).unwrap();
    assert_eq!(wait_end(&s, &id, 30), Status::Finished);
    let db = fx.db();
    let known = |what: &str| {
        let k = ci::scan(&db, &fx.card);
        assert!(k.len() == 5 && k.iter().all(|k| k.duplicate && !k.probable), "{what}: {k:?}");
        for k in &k {
            let image = ci::library_image_of(&db, k).unwrap_or_else(|| panic!("{what}: {}", k.path.display()));
            let name: String = db.conn.query_row("SELECT d.name FROM image b JOIN file d ON d.id = b.file WHERE b.id = ?1", [image], |r| r.get(0)).unwrap();
            assert_eq!(std::fs::read(fx.target.join(&name)).unwrap(), std::fs::read(&k.path).unwrap(), "{what}");
        }
    };
    known("by its origin");
    // renamed once more in the library
    let ids: Vec<i64> = ["Trip_005.CR3", "Trip_008.JPG"].iter().map(|n| db.conn.query_row("SELECT id FROM file WHERE name = ?1", [n], |r| r.get(0)).unwrap()).collect();
    for id in &ids {
        db.conn.execute("UPDATE file SET name = 'x' || name WHERE id = ?1", [id]).unwrap();
        let n: String = db.conn.query_row("SELECT name FROM file WHERE id = ?1", [id], |r| r.get(0)).unwrap();
        std::fs::rename(fx.target.join(&n[1..]), fx.target.join(&n)).unwrap();
    }
    known("renamed since");
    // another reader, another mount: only the content tells
    db.conn.execute("DELETE FROM import_origin", []).unwrap();
    known("by its content");
    // a second order brings nothing, but its photos get the details
    let before = names(&fx.target);
    let mut o = named(&fx, Mode::CopyFiles);
    o.options.collection = CollectionTarget::New("Nochmal".into());
    s.take_events();
    let id = s.enqueue(o).unwrap();
    assert_eq!(wait_end(&s, &id, 30), Status::Finished);
    s.stop();
    assert_eq!(names(&fx.target), before);
    let n: i64 = db.conn.query_row("SELECT count(*) FROM collection_image ci JOIN collection c ON c.id = ci.collection WHERE c.name = 'Nochmal'", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 5);
}

#[test]
fn names_follow_day_camera_and_original() {
    let fx = fixture("names-pattern");
    let s = Service::start(fx.config(Hooks::default()));
    let mut o = fx.order(Mode::CopyFiles, false);
    // no two photos get one name although the pattern gives every photo of the day the same
    o.options.name_pattern = "{YYYY}-{MM}-{DD}".into();
    let day = o.candidates[0].tag.clone();
    let id = s.enqueue(o).unwrap();
    assert_eq!(wait_end(&s, &id, 30), Status::Finished);
    s.stop();
    assert_eq!(names(&fx.target), {
        let mut v = vec!["C.JPG".to_string(), format!("{day}-1.JPG"), format!("{day}-2.JPG"), format!("{day}-3.JPG"), format!("{day}.CR3"), format!("{day}.JPG"), format!("{day}.xmp")];
        v.sort();
        v
    });
    // the options survive the journal; one written before names existed keeps the names
    let opt = Options { name_pattern: "{name}_{n}".into(), name_start: 0, mode: Mode::CopyFiles, ..Default::default() };
    let back = Options::from_json(&opt.to_json());
    assert_eq!((back.name_pattern.as_str(), back.name_start), ("{name}_{n}", 0));
    let mut old = opt.to_json();
    old.as_object_mut().unwrap().retain(|k, _| !k.starts_with("name"));
    let old = Options::from_json(&old);
    assert!(old.naming().is_none() && old.name_start == 1);
    assert!(Options { mode: Mode::InPlace, ..opt }.naming().is_none());
}
