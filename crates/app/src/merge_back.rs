//! The way out of the merge area: back to where it was entered from, at the same place, with the same selection –
//! whatever merged photos were looked at meanwhile. Noted once on entering ([`App::merge_back_note`]); the area itself
//! never changes the view of the library (`library_guest.rs`).

use crate::library_ui::library_guest::Place;
use crate::area_tray::AreaTray;
use crate::App;

/// Where the area was entered from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    Grid,
    Photo,
}

impl Origin {
    /// The button in the head of the area.
    pub fn label(self) -> &'static str {
        match self {
            Origin::Grid => "‹ Raster",
            Origin::Photo => "‹ Foto",
        }
    }
}

#[derive(Clone)]
pub(crate) struct Back {
    pub from: Origin,
    pub place: Place,
    /// photos marked in the filmstrip
    marked: Vec<i64>,
    /// name of the folder, collection … that was shown
    pub source: String,
}

impl Back {
    fn tip(&self) -> String {
        let to = crate::trf!("Zurück zu „{a}“, an dieselbe Stelle", a = self.source);
        if self.from == Origin::Grid { crate::lr::with_shortcut(&to, "grid") } else { crate::tr("Zurück zum Foto").to_string() }
    }
}

impl App {
    /// The head of the area's left fach with the button that leads out.
    pub(crate) fn merge_back_button<'a>(&self, tray: AreaTray<'a>) -> AreaTray<'a> {
        match &self.merge_area.back {
            _ if self.merge_area.overview.behind => tray.back("‹ Übersicht", crate::tr("Zurück zur Übersicht").to_string()),
            Some(b) => tray.back(b.from.label(), b.tip()),
            None => tray,
        }
    }

    pub(crate) fn merge_back_note(&mut self) -> Back {
        let grid = self.in_grid();
        let marked = self.entries.iter().filter(|e| e.selected && !grid).map(|e| e.image).collect();
        let place = if let (false, Some(a)) = (grid, self.active_photo()) { self.lib.place_at(a) } else { self.lib.place(grid) };
        Back { from: if grid { Origin::Grid } else { Origin::Photo }, place, marked, source: self.lib.source_title() }
    }

    /// Back there. `grid`: to the grid even when it was entered from a photo.
    pub(crate) fn merge_back_go(&mut self, back: Back, grid: bool) {
        self.lib.return_to(back.place);
        if grid || back.from == Origin::Grid {
            self.grid_as_left();
            self.lib.hold_grid_place();
            return;
        }
        self.sync_source(false);
        self.entries.iter_mut().for_each(|e| e.selected = back.marked.contains(&e.image));
    }

    /// "Im Raster zeigen": out of the area to the merged photo in its folder.
    pub(crate) fn merge_show_in_grid(&mut self, image: i64) {
        self.merge_area.back = None;
        self.lib.drop_guest();
        self.show_photos(false);
        self.lib.show_folder(image);
    }

    /// The photo at hand is stayed with (Entwickeln, the film lab, its frames in the grid): the view has to hold it.
    pub(crate) fn merge_back_drop(&mut self) {
        if self.merge_area.back.take().is_none() || !self.lib.has_guest() {
            return;
        }
        let Some(image) = self.active_photo() else { return };
        self.lib.drop_guest();
        let mut actions = Vec::new();
        self.lib.show_merge(image, &mut actions);
        actions.retain(|a| !matches!(a, crate::library_ui::Action::Status(_) | crate::library_ui::Action::Develop));
        self.library_actions(actions);
        self.sync_source(false);
    }
}
