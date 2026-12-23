//! A few files added to the library get their texts read at once, whatever the previews still have to do: the upkeep
//! thread does not wait for the preview backlog or for its 300 s timer (six files of a new folder showed their texts
//! only minutes after the import, report of a user with a Thunderbolt SSD).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use library::db::Db;
use library::header_pass::Pace;
use library::upkeep::{self, Chore, Event, Pacer};
use pools::platform::Priority;

struct TestPacer(AtomicUsize);

impl Pacer for TestPacer {
    fn pace(&self) -> Pace {
        Pace { priority: Priority::Background, threads: 2 }
    }
    fn held(&self) -> bool {
        false
    }
    fn changed(&self, _: Event) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
    fn on_mains(&self) -> bool {
        true
    }
}

/// JPEG with a title and a city in its XMP packet (the texts the header pass reads).
fn jpeg_with_texts(path: &std::path::Path, title: &str) {
    let xmp = format!(
        r#"<x:xmpmeta><rdf:RDF><rdf:Description photoshop:City="Lyon"><dc:title><rdf:Alt><rdf:li xml:lang="x-default">{title}</rdf:li></rdf:Alt></dc:title></rdf:Description></rdf:RDF></x:xmpmeta>"#
    );
    let payload: Vec<u8> = [&b"http://ns.adobe.com/xap/1.0/\0"[..], xmp.as_bytes()].concat();
    let mut j = vec![0xff, 0xd8, 0xff, 0xe1];
    j.extend(((payload.len() + 2) as u16).to_be_bytes());
    j.extend(payload);
    j.extend([0xff, 0xda, 0, 2]);
    std::fs::write(path, j).unwrap();
}

#[test]
fn texts_of_a_few_new_files_come_without_waiting_for_previews() {
    let d = std::env::temp_dir().join(format!("graineo-upkeep-small-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let photos = d.join("new");
    std::fs::create_dir_all(&photos).unwrap();
    // the data folder of this process (the upkeep thread opens the library by itself)
    unsafe { std::env::set_var("GRAINEO_DATA_DIR", d.join("data")) };
    std::fs::create_dir_all(d.join("data")).unwrap();
    for i in 0..6 {
        jpeg_with_texts(&photos.join(format!("N{i}.jpg")), &format!("Verzug {i}"));
    }
    let db = Db::standard().unwrap();
    library::reconcile::add_folder(&db, &photos, &|_| {}).unwrap();
    let unread = |db: &Db| db.conn.query_row("SELECT count(*) FROM file WHERE text_read = 0", [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(unread(&db), 6, "the sync itself does not read the texts");

    // the previews of the grid have a long backlog (the new RAW files are still being developed)
    upkeep::report_open(Chore::Raster, 5000);
    upkeep::start(Box::new(TestPacer(AtomicUsize::new(0))));
    upkeep::wake(false);
    let t = Instant::now();
    while unread(&db) > 0 && t.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(unread(&db), 0, "texts read after {:?}", t.elapsed());
    assert!(t.elapsed() < Duration::from_secs(8));
    upkeep::stop();
    let _ = std::fs::remove_dir_all(&d);
}
