//! A tray calls its sections in the order they are shown (1.8.0 rebuild).
//!
//! A tray's code does not draw its sections one after the other in code order any more: it hands each of them to a
//! [`Tray`] as a closure ([`Tray::add`], with the section's title), and [`Tray::run`] calls them in the tray's display
//! order (the user's order, `section_dock::call_order`): the docked ones first, top to bottom, then those lying in a
//! zone of a side panel or in a floating field. The default order below the user's is the register's
//! (`sections::registry`), not the order of the `add` calls. So every docked section is placed below the ones shown
//! above it, whose heights are known from this very pass – no slot rests on the heights of the last pass, no pass is discarded
//! because a section shown higher up was drawn later, and a tray that is not shown (another tool active,
//! `section_dock::fields_only`) calls only its sections in zones and fields.
//!
//! What a closure draws besides its section (a hint below it, a button after it) belongs to that section and moves
//! with it; what the tray draws before [`Tray::run`] stays at its top. The closures get the tray's mutable state as
//! one argument (`C`, e.g. the app), so each borrows it only while it is drawn.

use eframe::egui;

/// A section handed to a [`Tray`]: its title and the code that draws it.
struct Item<'a, C> {
    title: &'static str,
    draw: Box<dyn FnOnce(&mut egui::Ui, &mut C) + 'a>,
}

/// The sections of a tray, collected in any order and drawn in display order: the user's order over the register's
/// default order (`sections::registry`; the order of the [`Tray::add`] calls does not count inside a tray).
pub struct Tray<'a, C> {
    items: Vec<Item<'a, C>>,
}

impl<C> Default for Tray<'_, C> {
    fn default() -> Self {
        Self { items: Vec::new() }
    }
}

impl<'a, C> Tray<'a, C> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Section `title` (registered for the tray, `sections::registry`): `draw` draws it with `sections::Section::new`
    /// with the same title, and whatever belongs to it.
    pub fn add(&mut self, title: &'static str, draw: impl FnOnce(&mut egui::Ui, &mut C) + 'a) {
        self.items.push(Item { title, draw: Box::new(draw) });
    }

    /// The titles handed in so far, in code order.
    pub fn titles(&self) -> Vec<&'static str> {
        self.items.iter().map(|i| i.title).collect()
    }

    /// Draw the sections in the tray's display order (inside `section_dock::scope`; outside a tray in code order).
    pub fn run(self, ui: &mut egui::Ui, cx: &mut C) {
        let keys: Vec<String> = self.items.iter().map(|i| crate::section_dock::key_of(i.title)).collect();
        let order = crate::section_dock::call_order(&keys);
        let mut items: Vec<Option<Item<'a, C>>> = self.items.into_iter().map(Some).collect();
        for i in order {
            if let Some(item) = items[i].take() {
                (item.draw)(ui, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Tray;
    use eframe::egui;

    /// A tray re-sorted by the user (the section drawn last in code order shown first) calls its sections in display
    /// order, and every slot rests on this pass's heights: while the heights change from pass to pass (opening, growing
    /// bodies) the slots lie one below the other without a gap or an overlap, and no pass is discarded (before stage 2:
    /// a pass was discarded whenever a section shown higher up was drawn later and its height had changed).
    #[test]
    fn a_tray_calls_its_sections_in_display_order_on_this_passs_heights() {
        const TRAY: &str = "test-dispatch";
        const TITLES: [&str; 3] = ["Erster", "Zweiter", "Dritter"];
        let key = crate::section_dock::key_of;
        crate::section_dock::change(TRAY, |l| l.order = ["Dritter", "Erster", "Zweiter"].iter().map(|t| key(t)).collect());
        let ctx = egui::Context::default();
        for pass in 0..4 {
            let mut called: Vec<&str> = Vec::new();
            let mut discard = true;
            let input = egui::RawInput { time: Some(pass as f64 * 0.05), screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 900.0))), ..Default::default() };
            crate::ui_test::run(&ctx, input, |ui| {
                crate::section_dock::scope(ui, TRAY, |ui| {
                    let mut tray = Tray::<Vec<&str>>::new();
                    for t in TITLES {
                        tray.add(t, move |ui, called| {
                            called.push(t);
                            crate::sections::Section::new(t).default_open(true).show(ui, |ui| {
                                ui.allocate_space(egui::vec2(100.0, 40.0 * (pass + 1) as f32));
                            });
                        });
                    }
                    tray.run(ui, &mut called);
                });
                discard = ui.ctx().will_discard();
            });
            assert_eq!(called, ["Dritter", "Erster", "Zweiter"], "pass {pass}");
            assert!(!discard, "pass {pass} discarded");
            let geo = crate::sections::geometry::tray(TRAY).expect("tray drawn");
            assert_eq!(geo.code, TITLES.map(key).to_vec(), "code order");
            let shown: Vec<String> = geo.slots.iter().map(|s| s.0.clone()).collect();
            assert_eq!(shown, ["Dritter", "Erster", "Zweiter"].map(key).to_vec());
            for w in geo.drawn.windows(2) {
                assert!((w[1].1.top() - w[0].1.bottom()).abs() < 0.5, "pass {pass}: {:?} then {:?}", w[0], w[1]);
            }
            let body = |k: &str| geo.heights[&key(k)];
            assert!(body("Dritter") > 40.0 * (pass + 1) as f32, "pass {pass}: the height of this pass");
        }
    }
}
