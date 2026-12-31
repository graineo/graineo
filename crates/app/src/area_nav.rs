//! The areas of the window and the way between them: Photos (grid or single image), Darkroom, Print, Merge.
//!
//! One owner for "which area has the middle" and for what a switch does (rail points, G / D / ⇧D / ⌘P, the menu View,
//! the test hook `GRAINEO_AREA_TEST`). The state itself still lives where its content is (`tab`, `darkroom.active`,
//! `merge_area.active`, `print_room.open`); this module only reads it ([`App::current_area`]) and changes it in one place
//! ([`App::switch_area`], [`App::show_photos`]). Photos remembers whether the grid or the single image was shown, so
//! the way back out of the darkroom or Print lands where the user left.

use crate::{App};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Area {
    Photos,
    Darkroom,
    Print,
    /// looking into a merged photo (merge_area.rs)
    Merge,
}

impl Area {
    pub(crate) const ALL: [Area; 4] = [Area::Photos, Area::Merge, Area::Darkroom, Area::Print];
    pub(crate) fn name(self) -> &'static str {
        match self { Area::Photos => "photos", Area::Darkroom => "darkroom", Area::Print => "print", Area::Merge => "merge" }
    }
    pub(crate) fn from_name(name: &str) -> Option<Area> {
        Area::ALL.into_iter().find(|a| a.name() == name)
    }
}

/// What the app needs to know to allow a switch.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Facts {
    pub has_photo: bool,
    /// the original of the active photo is on a location that is not reachable
    pub unreachable: bool,
    /// a print is running (its progress and cancel button are in Print)
    pub print_busy: bool,
    /// the browser has no printer
    pub no_printer: bool,
    /// the browser has no darkroom (no film simulation there)
    pub no_darkroom: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// refused without a word (nothing to open, a running job holds its area)
    Silent,
    /// refused with this note in the status line
    Say(String),
}

/// May the middle go from `from` to `to`? Pure, so the matrix is testable.
pub(crate) fn refusal(from: Area, to: Area, f: Facts) -> Option<Refusal> {
    if from == to { return None; }
    // a running print keeps its area (its progress and cancel button are there)
    if from == Area::Print && f.print_busy { return Some(Refusal::Silent); }
    match to {
        Area::Photos => None,
        Area::Darkroom if f.no_darkroom => Some(Refusal::Say(crate::tr("Filmlabor: im Browser nicht verfügbar").to_string())),
        Area::Darkroom if !f.has_photo => Some(Refusal::Silent),
        Area::Darkroom if f.unreachable => Some(Refusal::Say(crate::tr("Filmlabor: Original nicht erreichbar – geht wieder, sobald der Speicherort verbunden ist").to_string())),
        Area::Darkroom => None,
        Area::Print if f.no_printer => Some(Refusal::Say(crate::tr("Drucken: im Browser nicht verfügbar").to_string())),
        Area::Print => None,
        Area::Merge => None,
    }
}

/// Who holds the selection of photos while an area has the middle: exactly one of the two holders, never their union.
/// The grid's selection lives in the library (`lib.selection`), the single views' (and the darkroom's, and Print's
/// mirror of the print room) in the filmstrip's marks (`entries[].selected`). The selection crosses over only at the
/// way between them: [`App::to_single_image`] adopts the grid's; the grid keeps (and restores) its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelectionHolder {
    Grid,
    Strip,
}

/// The holder of the selection in `area` (`in_grid`: the grid is the middle of Photos).
pub(crate) fn selection_holder(area: Area, in_grid: bool) -> SelectionHolder {
    if area == Area::Photos && in_grid { SelectionHolder::Grid } else { SelectionHolder::Strip }
}

/// Memory of the area Photos.
#[derive(Default)]
pub(crate) struct AreaNav {
    /// the single image (not the grid) was shown when Photos was left; the way back restores it
    photos_single: bool,
    /// the area Print was opened over (Photos or Darkroom): the way back "Fotos" ends that one's state, never a
    /// leftover flag; `darkroom.active` is true under Print exactly when this is the darkroom
    under: Option<Area>,
}

impl App {
    /// The area that owns the middle now.
    pub(crate) fn current_area(&self) -> Area {
        if self.print_room.open { Area::Print } else if self.merge_area_active() { Area::Merge } else if self.darkroom_active() { Area::Darkroom } else { Area::Photos }
    }

    /// Photos is about to be left (every way into another area): remember whether the grid or the single image
    /// was shown, so the way back lands there.
    pub(crate) fn remember_photos(&mut self) {
        if self.current_area() == Area::Photos {
            self.area_nav.photos_single = !self.in_grid();
        }
    }

    /// The area Print was opened over, while Print is shown.
    pub(crate) fn area_under_print(&self) -> Option<Area> {
        self.area_nav.under.filter(|_| self.print_room.open)
    }

    /// Photos was left from the single image (the point's tooltip names where it leads back to).
    pub(crate) fn area_nav_single(&self) -> bool { self.area_nav.photos_single }

    fn area_facts(&self) -> Facts {
        Facts {
            has_photo: self.has_photo(),
            unreachable: self.active_unreachable(),
            print_busy: self.print_room.open && self.print_room.busy(),
            no_printer: crate::browser::desktop_only(crate::menu::Cmd::Print),
            no_darkroom: crate::browser::desktop_only(crate::menu::Cmd::Darkroom),
        }
    }

    /// Why the point of `to` is not usable now (for its tooltip); `None` = usable.
    pub(crate) fn area_blocked(&self, to: Area) -> Option<Refusal> {
        refusal(self.current_area(), to, self.area_facts())
    }

    /// Go to `to`. Returns whether the area was reached (or already shown).
    pub(crate) fn switch_area(&mut self, to: Area) -> bool {
        match to {
            Area::Photos => self.go_photos(None),
            _ => self.go_area(to),
        }
    }

    /// Photos as the grid (`single == false`) or the single image, from wherever the middle is now.
    pub(crate) fn show_photos(&mut self, single: bool) -> bool {
        self.go_photos(Some(single))
    }

    fn go_area(&mut self, to: Area) -> bool {
        let from = self.current_area();
        if let Some(r) = refusal(from, to, self.area_facts()) {
            if let Refusal::Say(note) = r { self.status = note; }
            return false;
        }
        if from == to { return true; }
        self.remember_photos();
        // looking into a stack does not go on under another area
        if from == Area::Merge {
            self.merge_back_drop();
            self.leave_merge_area();
        }
        if to == Area::Print {
            self.area_nav.under = Some(if from == Area::Merge { Area::Photos } else { from });
            // a darkroom flag left over from before cannot stay hidden under Print
            if from == Area::Photos && self.darkroom.active { self.leave_darkroom(); }
        }
        match to {
            Area::Darkroom => {
                if from == Area::Print { self.close_print_room(); }
                self.enter_darkroom();
            }
            // the darkroom stays under Print, as before (its state is kept for the way back)
            Area::Print => self.open_print_room(None, None),
            Area::Merge => {
                if from == Area::Print { self.close_print_room(); }
                if self.darkroom.active { self.leave_darkroom(); }
                self.enter_merge_area();
            }
            Area::Photos => {}
        }
        self.trace_area(from);
        true
    }

    fn go_photos(&mut self, single: Option<bool>) -> bool {
        let from = self.current_area();
        if let Some(r) = refusal(from, Area::Photos, self.area_facts()) {
            if let Refusal::Say(note) = r { self.status = note; }
            return false;
        }
        if from == Area::Merge {
            // the way back leads where the area was entered from; to stay with the photo has to be asked for
            let staying = single == Some(true);
            match if staying { None } else { self.merge_area.back.take() } {
                Some(back) => {
                    self.leave_merge_area();
                    self.merge_back_go(back, single == Some(false));
                    self.area_nav.photos_single = !self.in_grid();
                    self.set_left_open(true);
                    self.trace_area(from);
                    return true;
                }
                None => self.merge_back_drop(),
            }
        }
        let single = single.unwrap_or(self.area_nav.photos_single);
        if from == Area::Print { self.close_print_room(); }
        if self.darkroom.active { self.leave_darkroom(); }
        if self.merge_area.active { self.leave_merge_area(); }
        if single { if self.in_grid() { self.to_single_image(); } } else if !self.in_grid() { self.to_grid(); }
        self.area_nav.photos_single = !self.in_grid();
        // the left fach of this surface of Photos stays as it was left (Look, History …); the side opens again
        if from != Area::Photos { self.set_left_open(true); }
        self.trace_area(from);
        true
    }

    /// `GRAINEO_AREA_TEST` (with `GRAINEO_DATA_DIR`): every switch as a line on stderr.
    fn trace_area(&self, from: Area) {
        if engine::env::var_os("GRAINEO_AREA_TEST").is_some() {
            let under = self.area_under_print().map_or(String::new(), |a| format!(", over {}", a.name()));
            let left = self.placement.view(self.area_view()).left_tool().map_or("home".to_string(), |t| format!("{t:?}"));
            eprintln!("area: {} -> {} ({}{under}, left {left})", from.name(), self.current_area().name(), if self.in_grid() { "raster" } else { "single" });
        }
    }

    /// `GRAINEO_AREA_TEST="darkroom@3;photos@6;print@9;grid@12;single@15"`: presses the area points (or G / D, `look` / `history` = the
    /// points of the left rail, `press-<area>` = an area point through the rail rule) like a click at these seconds.
    pub(crate) fn area_test_hook(&mut self, ctx: &egui::Context) {
        let Some(spec) = engine::env::var("GRAINEO_AREA_TEST").ok().filter(|_| engine::env::var_os("GRAINEO_DATA_DIR").is_some()) else { return };
        let now = ctx.input(|i| i.time);
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        let id = egui::Id::new("area-test-done");
        for (n, step) in spec.split(';').enumerate() {
            let Some((what, at)) = step.split_once('@') else { continue };
            let Ok(at) = at.trim().parse::<f64>() else { continue };
            let done = ctx.data(|d| d.get_temp::<Vec<usize>>(id)).unwrap_or_default();
            if now < at || done.contains(&n) { continue }
            ctx.data_mut(|d| { let mut v = done.clone(); v.push(n); d.insert_temp(id, v); });
            match what.trim() {
                "grid" => { self.show_photos(false); }
                "single" => { self.show_photos(true); }
                // the point of the look in the left rail (the same method the click calls)
                "look" => {
                    self.rail_press(crate::rail_rules::Point::Tool(crate::workspace::ToolTab::FilmLook));
                    self.trace_area(self.current_area());
                }
                // the history point of the rail, and the area points pressed like a click (the rail rule decides)
                "history" => {
                    self.rail_press(crate::rail_rules::Point::Tool(crate::workspace::ToolTab::History));
                    self.trace_area(self.current_area());
                }
                press if press.starts_with("press-") => if let Some(a) = Area::from_name(&press["press-".len()..]) {
                    let from = self.current_area();
                    self.rail_press(crate::rail_rules::Point::Area(a));
                    self.trace_area(from);
                },
                other => if let Some(a) = Area::from_name(other) { self.switch_area(a); },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tab;

    fn facts() -> Facts { Facts { has_photo: true, ..Default::default() } }

    #[test]
    fn matrix_of_all_switches() {
        for from in Area::ALL {
            for to in Area::ALL {
                assert_eq!(refusal(from, to, facts()), None, "{from:?} -> {to:?}");
            }
        }
    }

    #[test]
    fn no_photo_keeps_the_darkroom_shut_but_not_photos_or_print() {
        let f = Facts::default();
        assert_eq!(refusal(Area::Photos, Area::Darkroom, f), Some(Refusal::Silent));
        assert_eq!(refusal(Area::Print, Area::Darkroom, f), Some(Refusal::Silent));
        assert_eq!(refusal(Area::Photos, Area::Print, f), None);
        assert_eq!(refusal(Area::Darkroom, Area::Photos, f), None);
        assert_eq!(refusal(Area::Darkroom, Area::Darkroom, f), None);
    }

    #[test]
    fn the_merge_area_is_always_open() {
        for from in [Area::Photos, Area::Darkroom, Area::Print] {
            assert_eq!(refusal(from, Area::Merge, Facts::default()), None);
        }
    }

    #[test]
    fn a_running_print_holds_its_area() {
        let f = Facts { print_busy: true, ..facts() };
        for to in [Area::Photos, Area::Darkroom, Area::Merge] {
            assert_eq!(refusal(Area::Print, to, f), Some(Refusal::Silent));
        }
        assert_eq!(refusal(Area::Print, Area::Print, f), None);
        assert_eq!(refusal(Area::Photos, Area::Print, f), None);
    }

    #[test]
    fn unreachable_original_says_why_only_for_the_darkroom() {
        let f = Facts { unreachable: true, ..facts() };
        assert!(matches!(refusal(Area::Photos, Area::Darkroom, f), Some(Refusal::Say(_))));
        assert_eq!(refusal(Area::Photos, Area::Print, f), None);
        assert_eq!(refusal(Area::Print, Area::Photos, f), None);
    }

    #[test]
    fn the_browser_has_no_print_area() {
        let f = Facts { no_printer: true, ..facts() };
        assert!(matches!(refusal(Area::Photos, Area::Print, f), Some(Refusal::Say(_))));
        assert_eq!(refusal(Area::Photos, Area::Darkroom, f), None);
    }

    #[test]
    fn the_browser_has_no_darkroom_area() {
        let f = Facts { no_darkroom: true, ..facts() };
        assert!(matches!(refusal(Area::Photos, Area::Darkroom, f), Some(Refusal::Say(_))));
        assert_eq!(refusal(Area::Photos, Area::Print, f), None);
    }

    #[test]
    fn names_round_trip() {
        for a in Area::ALL { assert_eq!(Area::from_name(a.name()), Some(a)); }
        assert_eq!(Area::from_name("develop"), None);
    }

    /// Print and back lands in the grid it was left from; without a photo the darkroom point does nothing.
    #[test]
    fn print_and_back_restores_the_grid() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx);
        let _app_lock = crate::ui_test::app_lock();
        let mut app = App::new(&cc);
        app.tab = Tab::Library;
        // no photo, whatever an earlier test left in the shared data folder
        app.entries.clear();
        assert_eq!(app.current_area(), Area::Photos);
        assert!(!app.switch_area(Area::Darkroom));
        assert_eq!(app.current_area(), Area::Photos);
        assert!(app.switch_area(Area::Print));
        assert_eq!(app.current_area(), Area::Print);
        assert!(app.switch_area(Area::Photos));
        assert_eq!(app.current_area(), Area::Photos);
        assert!(app.in_grid());
    }
}
