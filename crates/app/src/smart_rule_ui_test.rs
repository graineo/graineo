//! The window of a smart collection: each step and ⌘Z on its state, and the whole way through the app (numbers from the
//! background, saving, changing, ⌘Z, the rule above the photos). Needs `GRAINEO_DATA_DIR`; invented photos.

use super::super::*;
use super::{Act, Window};
use eframe::App as _;
use library::rule_rows::{Op, Rule};
use std::time::Duration;
use sysdirs::clock::Instant;

fn new(rule: &str) -> Window {
    Window::new(None, String::new(), None, Rule::read(rule))
}

fn text(w: &Window) -> String {
    w.text().unwrap()
}

#[test]
fn every_step_goes_back() {
    let mut w = new("");
    assert!(!w.complete() && w.state.name.is_empty(), "an empty row is no rule");
    let start = w.state.clone();
    let steps = [
        Act::Values(0, 0, vec!["3".into()]),
        Act::Op(0, 0, Op::Equal),
        Act::Group,
        Act::Values(1, 0, vec!["5".into()]),
        Act::Values(1, 1, vec!["red".into(), "green".into()]),
        Act::AddTo(1, "flag"),
        Act::Remove(1, 2),
        Act::Add("iso"),
        Act::Type(2, 0, 0, "800".into()),
        Act::Op(2, 0, Op::Between),
        Act::Type(2, 0, 1, "1600".into()),
        Act::Remove(1, 0),
        Act::Any(true),
        Act::Parent(Some(7)),
        Act::Switch,
    ];
    let mut states = vec![start];
    for a in steps {
        w.act(a);
        states.push(w.state.clone());
    }
    assert_eq!(text(&w), "rating:3 | label:red | label:green | iso:800-1600");
    assert!(w.complete());
    for want in states.iter().rev().skip(1) {
        w.act(Act::Undo);
        assert_eq!(w.state, *want);
    }
    w.act(Act::Undo);
    for want in &states[1..] {
        w.act(Act::Redo);
        assert_eq!(w.state, *want);
    }
}

#[test]
fn the_name_follows_until_it_is_typed_and_typing_is_one_step() {
    let mut w = new("rating:>=3");
    assert_eq!(w.state.name, "★★★");
    w.act(Act::Add("camera"));
    w.act(Act::Values(1, 0, vec!["X100V".into()]));
    assert_eq!(w.state.name, "★★★ · X100V");
    for t in ["B", "Be", "Best"] {
        w.act(Act::Name(t.into()));
    }
    w.act(Act::Values(0, 0, vec!["4".into()]));
    assert_eq!(w.state.name, "Best");
    w.act(Act::Undo);
    w.act(Act::Undo);
    assert_eq!(w.state.name, "★★★ · X100V", "one step for the whole word");
    w.act(Act::Values(0, 0, vec!["5".into()]));
    assert_eq!(w.state.name, "★★★★★ · X100V", "follows again");
}

#[test]
fn a_name_typed_in_another_case_is_the_one_of_the_list() {
    let typed = ["SIGMA DP3 Merrill".to_string()];
    assert!(super::toggled(&typed, "Sigma DP3 Merrill").is_empty());
    assert_eq!(super::toggled(&typed, "Sigma DP2 Merrill").len(), 2);
}

#[test]
fn what_cannot_be_joined_by_or_is_refused() {
    let mut w = new("-label:red -label:blue rating:3");
    w.act(Act::Any(true));
    assert!(!w.state.rule.any);
    w.act(Act::Values(0, 0, vec!["red".into()]));
    w.act(Act::Any(true));
    assert!(w.state.rule.any);
    w.act(Act::Values(0, 0, vec!["red".into(), "green".into()]));
    assert_eq!(text(&w), "-label:green | rating:3", "the last one chosen");
    w.act(Act::Group);
    assert_eq!(w.state.rule.clauses.len(), 2, "no groups where one is enough");
}

#[test]
fn nothing_not_understood_is_saved_or_dropped() {
    let mut w = new("rating:3");
    w.act(Act::Add("iso"));
    w.act(Act::Type(1, 0, 0, "viel".into()));
    assert!(!w.complete() && w.text().is_none());
    w.act(Act::Switch);
    assert!(w.state.expression.is_none(), "rows stay while one is not understood");
    w.act(Act::Type(1, 0, 0, "800".into()));
    w.act(Act::Switch);
    assert_eq!(w.state.expression.as_deref(), Some("rating:3 iso:>=800"));
    w.act(Act::Expression("time:>=20 | time:<=6 sterne:2".into()));
    w.act(Act::Switch);
    assert_eq!((w.state.rule.clauses.len(), text(&w).as_str()), (2, "time:>=20 | time:<=6 sterne:2"));
}

struct Run {
    ctx: egui::Context,
    app: crate::App,
    time: f64,
    size: egui::Vec2,
}

impl Run {
    fn frame(&mut self) -> egui::FullOutput {
        self.time += 0.05;
        let mut input = egui::RawInput { time: Some(self.time), focused: true, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)), ..Default::default() };
        input.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { focused: Some(true), ..Default::default() });
        self.app.raw_input_hook(&self.ctx, &mut input);
        let out = crate::ui_test::run(&self.ctx, input, |ui| self.app.ui(ui, &mut eframe::Frame::_new_kittest()));
        self.app.handle_results(&self.ctx);
        sysdirs::thread::sleep(Duration::from_millis(5));
        out
    }

    fn until(&mut self, what: &str, mut ok: impl FnMut(&mut crate::App) -> bool) {
        let start = Instant::now();
        while !ok(&mut self.app) {
            self.frame();
            assert!(start.elapsed() < Duration::from_secs(30), "{what}");
        }
    }

    /// Everything written on the window as drawn.
    fn texts(&mut self) -> String {
        fn collect(s: &egui::Shape, out: &mut String) {
            match s {
                egui::Shape::Text(t) => {
                    out.push_str(t.galley.text());
                    out.push('\n');
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
                _ => {}
            }
        }
        let mut out = String::new();
        self.frame().shapes.iter().for_each(|s| collect(&s.shape, &mut out));
        out
    }

    fn act(&mut self, a: Act) {
        self.app.lib.smart_rule.as_mut().unwrap().act(a);
    }

    fn save(&mut self) {
        let mut w = self.app.lib.smart_rule.take().unwrap();
        assert!(w.complete());
        self.app.lib.save_smart_rule(&mut w);
        self.app.lib.smart_rule = Some(w);
        self.until("saved", |a| a.lib.smart_rule.is_none());
        assert!(self.app.lib.dialog.is_none());
    }

    fn rule(&self, id: i64) -> Option<String> {
        self.app.lib.collections.iter().find(|c| c.id == id).and_then(|c| c.search.clone())
    }
}

#[test]
fn create_change_and_take_back_in_the_app() {
    assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
    let _app_lock = crate::ui_test::app_lock();
    let base = sysdirs::temp_dir().join(format!("graineo-smart-rule-{}", sysdirs::process::id()));
    let db = Db::standard().unwrap();
    for t in ["collection", "image", "file", "folder", "root_folder"] {
        db.conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
    }
    let root = db.create_root(&format!("{}/", library::nfc(&base.to_string_lossy())), "smart", "own", None).unwrap();
    let folder = db.create_folder(root, "fotos/", None).unwrap();
    for n in 0..12 {
        db.conn
            .execute(
                "INSERT INTO file(folder, name, format, capture_time, camera, iso, size, mtime, exif, text_read, xmp_read) VALUES(?1, ?2, 'JPG', ?3, ?4, ?5, 1, 1, 1, 1, 1)",
                (folder, format!("S{n}.JPG"), format!("20{}-12-05T10:00:00", 15 + n), if n % 3 == 0 { "Alpha" } else { "Beta" }, 100 * (n + 1)),
            )
            .unwrap();
        db.conn.execute("INSERT INTO image(file, stars) VALUES(?1, ?2)", (db.conn.last_insert_rowid(), n % 6)).unwrap();
    }
    let (old, _) = db.save_smart_new("Alt", "rating:>=4").unwrap();
    db.conn.execute("UPDATE collection SET search = 'sterne:>=4 time:>=9 | time:<=3' WHERE id = ?1", [old]).unwrap();
    db.conn.execute("INSERT INTO collection(id, name, kind, translatable) VALUES(900, 'Fremd', 2, 0)", []).unwrap();

    let ctx = egui::Context::default();
    let app = crate::App::new(&eframe::CreationContext::_new_kittest(ctx.clone()));
    let mut r = Run { ctx, app, time: 10.0, size: egui::vec2(1400.0, 1000.0) };
    r.app.tab = crate::Tab::Library;
    r.app.lib.set_source(Source::All);
    r.app.lib.reload();
    r.until("loaded", |a| a.lib.rows.len() == 12);

    // new: numbers of the rows and of the whole rule, names with their photos
    r.app.lib.new_smart_rule(None, "");
    r.act(Act::Values(0, 0, vec!["2".into()]));
    r.act(Act::Add("camera"));
    r.act(Act::Values(1, 0, vec!["Alpha".into()]));
    r.until("counted", |a| a.lib.smart_rule.as_ref().is_some_and(|w| w.counter.settled() && w.numbers.len() == 2));
    let w = r.app.lib.smart_rule.as_ref().unwrap();
    let numbers: Vec<usize> = w.state.rule.rows().map(|x| w.numbers[&x.id]).collect();
    assert_eq!((numbers, w.counter.hits.clone().unwrap().photos), (vec![8, 4], 2), "stars 0…5 twice, every third Alpha");
    assert_eq!(w.counter.names("camera").unwrap().iter().map(|n| (n.name.clone(), n.photos)).collect::<Vec<_>>(), [("Beta".to_string(), 8), ("Alpha".to_string(), 4)]);
    let shown = r.texts();
    for t in ["Smart-Sammlung erstellen", "Alle müssen zutreffen", "Alpha", "2 Fotos", "★★ · Alpha"] {
        assert!(shown.contains(t), "{t}: {shown}");
    }
    // the old number stays until the new one is there
    r.act(Act::Op(0, 0, Op::AtMost));
    r.frame();
    assert_eq!(r.app.lib.smart_rule.as_ref().unwrap().numbers.len(), 2);
    r.act(Act::Undo);
    r.save();
    let Source::Smart(id) = r.app.lib.source else { panic!("the new one is shown") };
    assert_eq!(r.rule(id).as_deref(), Some("rating:>=2 camera:=\"Alpha\""));
    r.until("shown", |a| a.lib.visible.len() == 2);
    let shown = r.texts();
    assert!(shown.contains("Kamera ist Alpha") && shown.contains("Bearbeiten …") && !shown.contains("⚙ rating"), "{shown}");

    // change: only the row touched is written anew; ⌘Z restores the old wording
    r.app.lib.edit_smart_rule(old);
    r.act(Act::Values(0, 0, vec!["5".into()]));
    r.act(Act::Name("Neu".into()));
    r.save();
    assert_eq!(r.rule(old).as_deref(), Some("rating:>=5 time:>=9 | time:<=3"));
    r.app.lib.manage_undo();
    r.until("taken back", |a| a.lib.collections.iter().any(|c| c.id == old && c.name == "Alt"));
    assert_eq!(r.rule(old).as_deref(), Some("sterne:>=4 time:>=9 | time:<=3"));
    // a new name alone leaves the rule word for word
    r.app.lib.edit_smart_rule(old);
    r.act(Act::Name("Nur der Name".into()));
    r.save();
    assert_eq!(r.rule(old).as_deref(), Some("sterne:>=4 time:>=9 | time:<=3"));

    // a rule from Lightroom without translation: said so, renamed it stays without, given one it counts
    r.app.lib.edit_smart_rule(900);
    assert!(r.texts().contains("Regel aus Lightroom nicht übersetzt"));
    r.act(Act::Name("Fremd 2".into()));
    r.save();
    assert_eq!(r.rule(900), None);
    r.app.lib.edit_smart_rule(900);
    r.act(Act::Values(0, 0, vec!["1".into()]));
    r.save();
    assert_eq!(r.rule(900).as_deref(), Some("rating:>=1"));

    // the window keeps its size whatever is in it, and stays inside a small window
    let window = |r: &mut Run| {
        r.frame();
        r.frame();
        r.ctx.memory(|m| m.area_rect(egui::Id::unique(("dialog", "smart-rule")))).unwrap()
    };
    r.app.lib.new_smart_rule(None, "");
    let first = window(&mut r);
    for _ in 0..12 {
        r.act(Act::Add("iso"));
    }
    assert_eq!(window(&mut r), first);
    r.act(Act::Switch);
    let text = window(&mut r);
    assert!((text.height() - first.height()).abs() < 1.5, "{text:?} {first:?}");
    r.act(Act::Switch);
    for size in [egui::vec2(700.0, 600.0), egui::vec2(560.0, 520.0)] {
        r.size = size;
        let small = window(&mut r);
        assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, size).contains_rect(small), "{size:?}: {small:?}");
    }
    drop(r);
    let _ = sysdirs::vfs::remove_dir_all(&base);
}
