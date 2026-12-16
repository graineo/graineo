//! The header of a section through the one API (`sections::Section`, step S7 of the section rebuild) with real pointer
//! events and modifier keys: a click opens/closes, ⌘-click takes the whole tray along, ⌥-click and a double click
//! reset a changed section (and switch it back on), the switch and the automatic button keep their own clicks. What a
//! gesture means is table-tested in `sections::head`; here it goes through egui, the drag machine and the model.

use eframe::egui;
use egui::{Modifiers, Pos2, Rect};

use crate::sections::api::SectionResponse;
use crate::sections::Section;

const TITLES: [&str; 3] = ["Kopf Eins", "Kopf Zwei", "Kopf Drei"];

/// What the three sections gave back in one frame.
#[derive(Default, Clone, Copy, Debug)]
struct Frame {
    first: SectionResponse,
}

struct Tray {
    ctx: egui::Context,
    name: &'static str,
    t: f64,
    /// the first section's switch
    off: bool,
}

impl Tray {
    fn new(name: &'static str) -> Self {
        let mut tr = Tray { ctx: egui::Context::default(), name, t: 0.0, off: false };
        for _ in 0..4 {
            tr.frame(vec![], Modifiers::NONE);
        }
        tr
    }

    /// One frame: the first section changed, with switch and automatic button; the others plain.
    fn frame(&mut self, mut events: Vec<egui::Event>, modifiers: Modifiers) -> Frame {
        self.t += 0.05;
        events.insert(0, egui::Event::ModifiersChanged(modifiers));
        let input = egui::RawInput { time: Some(self.t), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(320.0, 800.0))), events, ..Default::default() };
        let mut out = Frame::default();
        let (name, off) = (self.name, &mut self.off);
        crate::ui_test::run(&self.ctx, input, |ui| {
            crate::sections::card::column(ui, |ui| {
                crate::section_dock::scope(ui, name, |ui| {
                    let mut sections = crate::sections::dispatch::Tray::<()>::new();
                    let (first, off) = (&mut out.first, &mut *off);
                    sections.add(TITLES[0], move |ui, _| {
                        *first = Section::new(TITLES[0]).default_open(true).changed(true).switch(off).auto(engine::auto::Auto::Tone, "Auto").show(ui, |ui| {
                            ui.allocate_space(egui::vec2(100.0, 60.0));
                        });
                    });
                    for &t in &TITLES[1..] {
                        sections.add(t, move |ui, _| {
                            Section::new(t).default_open(true).show(ui, |ui| {
                                ui.allocate_space(egui::vec2(100.0, 60.0));
                            });
                        });
                    }
                    sections.run(ui, &mut ());
                });
            });
        });
        out
    }

    /// The header of section `i` as drawn (its slot's top, card header height).
    fn head(&self, i: usize) -> Rect {
        let key = crate::section_dock::key_of(TITLES[i]);
        let top = crate::sections::geometry::slot_top(self.name, &key).expect("drawn");
        Rect::from_min_size(egui::pos2(0.0, top), egui::vec2(320.0, crate::sections::card::HEAD_H))
    }

    /// A click at `p` with `m` held: press, release; the frames' responses merged.
    fn click(&mut self, p: Pos2, m: Modifiers) -> Frame {
        let ev = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: m };
        let a = self.frame(vec![egui::Event::PointerMoved(p), ev(true)], m);
        let b = self.frame(vec![ev(false)], m);
        let c = self.frame(vec![], m);
        let any = |f: fn(&Frame) -> bool| f(&a) || f(&b) || f(&c);
        Frame { first: SectionResponse { reset: any(|f| f.first.reset), action: any(|f| f.first.action), link: false, plus: None, menu_entry: None } }
    }

    fn open(&self, i: usize) -> Option<bool> {
        crate::sections::runtime::is_open(&format!("{}/{}", self.name, crate::section_dock::key_of(TITLES[i])))
    }
}

/// On the title, left in the header (away from the buttons at the right).
fn on_title(r: Rect) -> Pos2 {
    egui::pos2(r.left() + 60.0, r.center().y)
}

#[test]
fn a_click_opens_and_closes_and_command_click_takes_the_tray_along() {
    let mut tr = Tray::new("head-test-click");
    let h = tr.head(1);
    tr.click(on_title(h), Modifiers::NONE);
    assert_eq!(tr.open(1), Some(false), "a click closes it");
    assert_eq!(tr.open(0), None, "the others stay as they are");
    let h = tr.head(1);
    tr.click(on_title(h), Modifiers::NONE);
    assert_eq!(tr.open(1), Some(true), "a second click opens it");
    // ⌘-click on an open one: every section of the tray closes
    let h = tr.head(2);
    tr.click(on_title(h), Modifiers::COMMAND);
    assert_eq!((tr.open(0), tr.open(1), tr.open(2)), (Some(false), Some(false), Some(false)), "⌘-click closes the whole tray");
    let h = tr.head(0);
    tr.click(on_title(h), Modifiers::COMMAND);
    assert_eq!((tr.open(0), tr.open(1), tr.open(2)), (Some(true), Some(true), Some(true)), "⌘-click opens the whole tray");
}

#[test]
fn alt_click_and_double_click_reset_a_changed_section_and_switch_it_on() {
    let mut tr = Tray::new("head-test-reset");
    tr.off = true;
    let h = tr.head(0);
    let f = tr.click(on_title(h), Modifiers::ALT);
    assert!(f.first.reset, "⌥-click resets");
    assert!(!tr.off, "a reset switches the section back on");
    assert_eq!(tr.open(0), None, "⌥-click does not open or close it");
    // ⌥-click on an unchanged section: an ordinary click
    let h = tr.head(1);
    tr.click(on_title(h), Modifiers::ALT);
    assert_eq!(tr.open(1), Some(false));
    // a double click: reset (its two clicks close and open it again); a pause first, or egui counts the ⌥-click above
    // as the first of three
    tr.t += 1.0;
    let h = tr.head(0);
    let a = tr.click(on_title(h), Modifiers::NONE);
    let b = tr.click(on_title(h), Modifiers::NONE);
    assert!(a.first.reset || b.first.reset, "a double click resets");
    assert_eq!(tr.open(0), Some(true), "and leaves it open");
}

#[test]
fn switch_and_automatic_button_keep_their_own_clicks() {
    let mut tr = Tray::new("head-test-buttons");
    let h = tr.head(0);
    // the cells from the right: menu ⋮ (26), switch (34), the automatic button left of them
    let switch = egui::pos2(h.right() - 26.0 - 17.0, h.center().y);
    tr.click(switch, Modifiers::NONE);
    assert!(tr.off, "the switch turns the section off");
    assert_eq!(tr.open(0), None, "and does not close it");
    tr.click(switch, Modifiers::NONE);
    assert!(!tr.off, "and on again");
    let auto = egui::pos2(h.right() - 26.0 - 34.0 - 14.0, h.center().y);
    let f = tr.click(auto, Modifiers::NONE);
    assert!(f.first.action, "the automatic button reports its click");
    assert_eq!(tr.open(0), None, "and does not close the section");
    assert!(!f.first.reset);
}
