//! Which rows the section BIBLIOTHEK of the left panel shows: the user's choice (menu ⋮ of the section, stored in the
//! settings) and the rules around it. Only the display: nothing here starts or stops a search in the background.
//!
//! "Alle Fotos" is always there; "Fehlende Fotos" and "Nicht verbunden" are warnings that come and go with their number;
//! every other row can be switched off. The row of the open view stays until the view is left. The rows themselves are
//! drawn in `library_ui.rs` (`left_panel`), in their fixed order.

use std::sync::Mutex;

use eframe::egui;
use serde_json::{json, Value};

use crate::lr;

/// Setting: the keys ([`PanelRow::key`]) of the rows switched off. The hidden ones are stored, so a row added later is shown.
const SETTING: &str = "libraryHiddenRows";

/// The choice in memory: the panel asks in every frame.
static CURRENT: Mutex<Option<Choice>> = Mutex::new(None);

/// A row of the section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelRow {
    All,
    Quick,
    Recent,
    Missing,
    Offline,
    Merged,
    Duplicates,
    Series,
    Best,
    People,
    NotInLibrary,
}

impl PanelRow {
    /// The rows with a tick in the menu, in the order of the panel.
    pub const CHOICES: [PanelRow; 8] = [PanelRow::Quick, PanelRow::Recent, PanelRow::Merged, PanelRow::Duplicates, PanelRow::Series, PanelRow::Best, PanelRow::People, PanelRow::NotInLibrary];

    /// Name in the settings; `None`: the row cannot be switched off.
    fn key(self) -> Option<&'static str> {
        match self {
            PanelRow::All | PanelRow::Missing | PanelRow::Offline => None,
            PanelRow::Quick => Some("quickCollection"),
            PanelRow::Recent => Some("lastImport"),
            PanelRow::Merged => Some("merged"),
            PanelRow::Duplicates => Some("duplicates"),
            PanelRow::Series => Some("series"),
            PanelRow::Best => Some("bestPhotos"),
            PanelRow::People => Some("people"),
            PanelRow::NotInLibrary => Some("notInLibrary"),
        }
    }

    /// Text of the tick in the menu.
    fn label(self) -> &'static str {
        match self {
            PanelRow::All => crate::tr("Alle Fotos"),
            PanelRow::Quick => crate::tr("Schnellsammlung"),
            PanelRow::Recent => crate::tr("Zuletzt importiert"),
            PanelRow::Missing => crate::tr("Fehlende Fotos"),
            PanelRow::Offline => crate::tr("Nicht verbunden"),
            PanelRow::Merged => crate::tr("Zusammengefügt"),
            PanelRow::Duplicates => crate::tr("Duplikate"),
            PanelRow::Series => crate::tr("Serien"),
            PanelRow::Best => crate::tr("Beste Fotos"),
            PanelRow::People => crate::tr("Personen"),
            PanelRow::NotInLibrary => crate::tr("Nicht in der Bibliothek"),
        }
    }
}

/// The rows switched off by the user.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    hidden: Vec<PanelRow>,
}

impl Choice {
    /// The stored choice (read from the settings once; [`menu`] is the only place that changes it).
    pub fn current() -> Choice {
        CURRENT.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| Choice::from_value(&library::settings::value(SETTING))).clone()
    }

    fn store(self) {
        library::settings::set(SETTING, self.to_value());
        *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = Some(self);
    }

    fn from_value(v: &Value) -> Choice {
        let keys: Vec<&str> = v.as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        Choice { hidden: PanelRow::CHOICES.into_iter().filter(|r| r.key().is_some_and(|k| keys.contains(&k))).collect() }
    }

    fn to_value(&self) -> Value {
        json!(PanelRow::CHOICES.iter().filter(|r| self.hidden.contains(r)).filter_map(|r| r.key()).collect::<Vec<_>>())
    }

    fn ticked(&self, row: PanelRow) -> bool {
        !self.hidden.contains(&row)
    }

    fn toggle(&mut self, row: PanelRow) {
        if self.ticked(row) {
            self.hidden.push(row);
        } else {
            self.hidden.retain(|r| *r != row);
        }
    }
}

/// What decides about the rows in one frame.
pub struct Rows {
    pub choice: Choice,
    /// photos whose file is missing / whose volume is not connected
    pub missing: usize,
    pub offline: usize,
    /// merged photos (HDR, focus stacks); the row is only there when there are any
    pub merged: usize,
    /// "Serien automatisch erkennen" is on, or the library has series or stacks without it (their only way in is the row)
    pub series: bool,
}

impl Rows {
    /// Is `row` shown? `open`: its view is the one on screen.
    pub fn shows(&self, row: PanelRow, open: bool) -> bool {
        open || match row {
            PanelRow::All => true,
            PanelRow::Missing => self.missing > 0,
            PanelRow::Offline => self.offline > 0,
            PanelRow::Merged => self.merged > 0 && self.choice.ticked(row),
            PanelRow::Series => self.series && self.choice.ticked(row),
            _ => self.choice.ticked(row),
        }
    }
}

/// Own block of the section's menu ⋮: a tick per row (the menu stays open) and the way to the switches of the
/// automatic detections.
pub fn menu(ui: &mut egui::Ui) {
    ticks(ui, true);
}

/// [`menu`] while there can be no row "Serien" ([`Rows::series`] is off).
pub fn menu_without_series(ui: &mut egui::Ui) {
    ticks(ui, false);
}

fn ticks(ui: &mut egui::Ui, series: bool) {
    let mut choice = Choice::current();
    for row in PanelRow::CHOICES {
        // without detection and series the row is away whatever the tick says: locked, with the reason
        let off = row == PanelRow::Series && !series;
        let hint = if off { crate::tr("aus") } else { "" };
        let resp = lr::menu_tick(ui, row.label(), hint, choice.ticked(row), !off);
        if off {
            // a disabled widget reports no hover: a hover area of its own over the same place
            let probe = ui.interact(resp.rect, resp.id.with("why"), egui::Sense::hover());
            lr::hover_tip(ui, &probe, crate::tr("Einstellungen → Bibliothek → Serien automatisch erkennen"));
        }
        if resp.clicked() {
            choice.toggle(row);
            choice.clone().store();
        }
    }
    ui.separator();
    if lr::menu_item_icon(ui, lr::Icon::Sliders, crate::tr("Automatik …"), true) {
        // the switches for series and faces stand in two sections of the settings: the search shows both
        crate::prefs::open_row("Bibliothek", crate::tr("automatisch erkennen"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(hidden: &[PanelRow], missing: usize, offline: usize, series: bool) -> Rows {
        Rows { choice: Choice { hidden: hidden.to_vec() }, missing, offline, merged: 0, series }
    }

    #[test]
    fn which_rows_are_shown() {
        use PanelRow::*;
        let every = [All, Quick, Recent, Missing, Offline, Duplicates, Series, Best, People, NotInLibrary];
        // (switched off, missing, offline, series, open view) → shown
        #[allow(clippy::type_complexity)]
        let table: &[(&[PanelRow], usize, usize, bool, Option<PanelRow>, &[PanelRow])] = &[
            // default: everything but the warnings without a number
            (&[], 0, 0, true, None, &[All, Quick, Recent, Duplicates, Series, Best, People, NotInLibrary]),
            (&[], 3, 0, true, None, &[All, Quick, Recent, Missing, Duplicates, Series, Best, People, NotInLibrary]),
            (&[], 0, 1, true, None, &[All, Quick, Recent, Offline, Duplicates, Series, Best, People, NotInLibrary]),
            // everything switched off: "Alle Fotos" and the warnings stay
            (&PanelRow::CHOICES, 0, 0, true, None, &[All]),
            (&PanelRow::CHOICES, 1, 1, true, None, &[All, Missing, Offline]),
            // a warning cannot be switched off
            (&[All, Missing, Offline], 2, 2, true, None, &every),
            // neither series detection nor series: no row, ticked or not
            (&[], 0, 0, false, None, &[All, Quick, Recent, Duplicates, Best, People, NotInLibrary]),
            (&[Series], 0, 0, false, None, &[All, Quick, Recent, Duplicates, Best, People, NotInLibrary]),
            // the open view keeps its row
            (&PanelRow::CHOICES, 0, 0, true, Some(Duplicates), &[All, Duplicates]),
            (&PanelRow::CHOICES, 0, 0, false, Some(Series), &[All, Series]),
            (&PanelRow::CHOICES, 0, 0, true, Some(People), &[All, People]),
            (&PanelRow::CHOICES, 0, 0, true, Some(Missing), &[All, Missing]),
        ];
        for (i, (hidden, missing, offline, detection, open, expected)) in table.iter().enumerate() {
            let r = rows(hidden, *missing, *offline, *detection);
            let shown: Vec<PanelRow> = every.into_iter().filter(|row| r.shows(*row, *open == Some(*row))).collect();
            assert_eq!(&shown, expected, "case {i}");
        }
        // merged photos: with the first one, unless switched off; the open view keeps its row
        let r = |hidden: &[PanelRow], merged| Rows { merged, ..rows(hidden, 0, 0, true) };
        assert!(r(&[], 1).shows(Merged, false) && !r(&[], 0).shows(Merged, false) && !r(&[Merged], 1).shows(Merged, false) && r(&[Merged], 0).shows(Merged, true));
    }

    #[test]
    fn choice_survives_the_settings() {
        assert_eq!(Choice::from_value(&Value::Null), Choice::default());
        let mut c = Choice::default();
        c.toggle(PanelRow::People);
        c.toggle(PanelRow::Quick);
        assert_eq!(c.to_value(), json!(["quickCollection", "people"]));
        let mut back = Choice::from_value(&c.to_value());
        assert!(!back.ticked(PanelRow::People) && !back.ticked(PanelRow::Quick) && back.ticked(PanelRow::Series));
        back.toggle(PanelRow::People);
        back.toggle(PanelRow::Quick);
        assert_eq!(back.to_value(), json!([]));
        // unknown names are ignored
        assert_eq!(Choice::from_value(&json!(["all", "missing", 7])), Choice::default());
    }
}
