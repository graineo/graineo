//! "Meine Filter": saved filters of the library. A filter has its own columns in its own order and, if wanted, values
//! (search text, flags, stars, labels, file type, column values). Without values it only swaps the columns.
//!
//! - Stored in the setting `myFilters`, each as text in the form of [`FilterState`] (`libraryView`). The stored record is
//!   kept whole: columns, values and keys of a newer version survive every change made here.
//! - The chosen filter and its columns as they are now belong to the remembered view ([`Chosen`]). The user's usual
//!   columns (setting `metadata_columns`) stay untouched while a filter is chosen.
//! - Choosing one sets the filters the way a click does (`refilter`), so the active photo stays in view.
//!
//! The button, its menu and the windows are in [`ui`].

use super::library_view_memory::{pair, FilterState};
use super::*;
use crate::library_filter as columns;
use serde_json::{json, Map, Value};

#[path = "my_filters_ui.rs"]
mod ui;
pub(super) use ui::{BUTTON_W, ICON_W};

const KEY: &str = "myFilters";
/// The filters that come with graineo: ID, name, columns.
const SUPPLIED: [(&str, &str, &[&str]); 3] = [("date", "Datum", &["year", "month", "day"]), ("place", "Ort", &["country", "region", "city", "place"]), ("technique", "Technik", &["camera", "shutter", "aperture", "iso"])];

/// A saved filter: the record as stored.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SavedFilter(Map<String, Value>);

/// The saved filters in the user's order, and the supplied ones not to show.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct List {
    pub filters: Vec<SavedFilter>,
    pub hidden: Vec<String>,
}

/// The chosen filter: its columns as they are now (IDs known here), and whether its search text is in force.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Chosen {
    pub id: String,
    pub columns: Vec<String>,
    pub text: bool,
}

#[derive(Default)]
pub(super) struct State {
    list: List,
    chosen: Option<Chosen>,
    window: Option<ui::Window>,
    /// test aid: draw the menu open
    open_menu: bool,
}

/// One value a filter sets, as shown and ticked in the window "Filter sichern".
#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Text,
    Flags,
    Stars,
    Labels,
    Merged,
    FileType,
    /// a column of [`columns`]; `true`: one of its number lists
    Column(usize, bool),
}

struct Item {
    part: Part,
    title: &'static str,
    value: String,
    /// the value where no title stands before it
    spoken: String,
}

/// The values of a filter one by one.
fn items(f: &FilterState, text: &str) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let mut add = |part, title, value: String, spoken: String| out.push(Item { part, title, value, spoken });
    if !text.is_empty() {
        add(Part::Text, "Suche", text.to_string(), format!("„{text}“"));
    }
    for (k, range, title, value, spoken) in columns::remembered_parts(&f.columns) {
        add(Part::Column(k, range), title, value, spoken);
    }
    let set = |bits: u8, names: Vec<(u8, String)>| names.into_iter().filter(|(bit, _)| bits & bit != 0).map(|(_, n)| n).collect::<Vec<_>>().join(", ");
    if f.flags != 0 {
        let t = set(f.flags, [(FLAG_PICKED, "Markiert"), (FLAG_NONE, "Ohne Flagge"), (FLAG_REJECTED, "Abgelehnt")].map(|(b, n)| (b, crate::tr(n).to_string())).to_vec());
        add(Part::Flags, "Markierung", t.clone(), t);
    }
    if f.stars_min != 0 {
        let t = match f.stars_min {
            1 => crate::tr("ab 1 Stern").to_string(),
            5 => crate::tr("5 Sterne").to_string(),
            n => crate::trf!("ab {n} Sterne", n = n),
        };
        add(Part::Stars, "Sterne", t.clone(), t);
    }
    if f.labels != 0 {
        let t = set(f.labels, (1..=5u8).map(|n| (1 << n, crate::label_names_ui::short(n, 16))).collect());
        add(Part::Labels, "Etikett", t.clone(), t);
    }
    if f.merged != 0 {
        let t = set(f.merged, library_filter_bar::MERGED_KINDS.map(|(b, k)| (b, k.name().to_string())).to_vec());
        add(Part::Merged, "Zusammengefügt", t.clone(), t);
    }
    if f.file_type != FILE_ALL {
        let t = set(f.file_type, vec![(FILE_RAW, "RAW".into()), (FILE_JPEG, "JPEG".into()), (FILE_OTHER, crate::tr("Andere").into())]);
        add(Part::FileType, "Dateityp", t.clone(), t);
    }
    out
}

/// Take a value out.
fn leave_out(f: &mut FilterState, text: &mut String, part: Part) {
    match part {
        Part::Text => text.clear(),
        Part::Flags => f.flags = 0,
        Part::Stars => f.stars_min = 0,
        Part::Labels => f.labels = 0,
        Part::Merged => f.merged = 0,
        Part::FileType => f.file_type = FILE_ALL,
        Part::Column(k, false) => f.columns.0.retain(|(c, _)| *c != k),
        Part::Column(k, true) => f.columns.1.retain(|(c, _)| *c != k),
    }
}

/// The columns this version can show, each once.
fn known(ids: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in ids.iter().filter(|id| columns::column_title(id).is_some()) {
        if !out.contains(id) {
            out.push(id.clone());
        }
    }
    out
}

fn column_names(ids: &[String]) -> String {
    ids.iter().filter_map(|id| columns::column_title(id)).map(crate::tr).collect::<Vec<_>>().join(", ")
}

/// A name for a filter: its values, else its columns.
fn suggested(ids: &[String], f: &FilterState, text: &str) -> String {
    let values: Vec<String> = items(f, text).into_iter().map(|i| i.spoken).collect();
    if values.is_empty() { column_names(ids) } else { values.join(", ") }
}

/// The same filters, whatever the order they were clicked in?
fn same(a: &FilterState, b: &FilterState) -> bool {
    let sorted = |list: &[(usize, String)], range: bool| {
        let mut v: Vec<(usize, String)> = list.iter().map(|(k, n)| (*k, if range { n.clone() } else { columns::value_identity(*k, n).to_string() })).collect();
        v.sort();
        v
    };
    let rest = |f: &FilterState| FilterState { columns: Default::default(), ..f.clone() };
    rest(a) == rest(b) && sorted(&a.columns.0, false) == sorted(&b.columns.0, false) && sorted(&a.columns.1, true) == sorted(&b.columns.1, true)
}

impl SavedFilter {
    fn new(id: &str, name: &str, ids: &[String], f: &FilterState, text: &str) -> Self {
        let mut s = SavedFilter(Map::new());
        s.0.insert("id".into(), json!(id));
        s.0.insert("name".into(), json!(name));
        s.set(ids, f, text);
        s
    }

    fn from_json(v: &Value) -> Option<Self> {
        let s = SavedFilter(v.as_object()?.clone());
        (!s.id().is_empty()).then_some(s)
    }

    fn str(&self, k: &str) -> &str {
        self.0.get(k).and_then(Value::as_str).unwrap_or_default()
    }
    pub fn id(&self) -> &str {
        self.str("id")
    }
    pub fn name(&self) -> &str {
        self.str("name")
    }
    fn text(&self) -> &str {
        self.str("text").trim()
    }
    fn rename(&mut self, name: &str) {
        self.0.insert("name".into(), json!(name));
    }

    /// All its columns, also those only a newer version knows.
    fn all_columns(&self) -> Vec<String> {
        self.0.get("columns").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| Some(v.as_str()?.to_string())).collect()).unwrap_or_default()
    }
    fn columns(&self) -> Vec<String> {
        known(&self.all_columns())
    }

    fn values(&self) -> FilterState {
        let mut f = FilterState::default().merged(&Value::Object(self.0.clone()));
        f.columns.0.retain(|(k, _)| columns::column_known(*k, false));
        f.columns.1.retain(|(k, _)| columns::column_known(*k, true));
        f
    }

    /// Stored column values this version does not understand.
    fn unknown_values(&self, key: &str) -> Vec<Value> {
        let range = key == "columnRanges";
        self.0.get(key).and_then(Value::as_array).map(|a| a.iter().filter(|v| pair(v).is_none_or(|(k, _)| !columns::column_known(k, range))).cloned().collect()).unwrap_or_default()
    }

    /// Does it filter, or only swap the columns?
    fn has_values(&self) -> bool {
        !self.text().is_empty() || self.values() != FilterState::default() || ["columnValues", "newColumnValues", "columnRanges"].iter().any(|k| !self.unknown_values(k).is_empty())
    }

    /// Take these columns and values; what this version does not know stays.
    fn set(&mut self, ids: &[String], f: &FilterState, text: &str) {
        let mut all = self.all_columns();
        if self.columns() != ids {
            all.retain(|id| columns::column_title(id).is_none());
            all.splice(0..0, ids.iter().cloned());
        }
        let unknown = ["columnValues", "newColumnValues", "columnRanges"].map(|k| (k, self.unknown_values(k)));
        self.0.insert("columns".into(), json!(all));
        self.0.insert("text".into(), json!(text));
        f.write(&mut self.0);
        for (k, more) in unknown {
            if let Some(a) = self.0.get_mut(k).and_then(Value::as_array_mut) {
                a.extend(more);
            }
        }
    }

    /// "Jahr, Monat, Land", "Kamera, Objektiv · ab 4 Sterne"
    fn summary(&self) -> String {
        let values: Vec<String> = items(&self.values(), self.text()).into_iter().map(|i| i.spoken).collect();
        [column_names(&self.columns()), values.join(", ")].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ")
    }
}

fn supplied() -> Vec<SavedFilter> {
    SUPPLIED
        .iter()
        .map(|(id, name, ids)| SavedFilter::new(id, crate::tr(name), &ids.iter().map(|i| i.to_string()).collect::<Vec<_>>(), &FilterState::default(), ""))
        // (the browser has no places)
        .filter(|f| !f.columns().is_empty())
        .collect()
}

impl List {
    pub fn to_json(&self) -> Value {
        json!({ "filters": self.filters.iter().map(|f| Value::Object(f.0.clone())).collect::<Vec<_>>(), "hidden": self.hidden })
    }

    pub fn from_json(v: &Value) -> Self {
        let array = |k: &str| v.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
        List { filters: array("filters").iter().filter_map(SavedFilter::from_json).collect(), hidden: array("hidden").iter().filter_map(|h| Some(h.as_str()?.to_string())).collect() }
    }

    /// The supplied filters that show.
    fn supplied(&self) -> Vec<SavedFilter> {
        supplied().into_iter().filter(|f| !self.hidden.iter().any(|h| h == f.id())).collect()
    }

    fn get(&self, id: &str) -> Option<SavedFilter> {
        self.filters.iter().find(|f| f.id() == id).cloned().or_else(|| self.supplied().into_iter().find(|f| f.id() == id))
    }

    fn own(&self, id: &str) -> bool {
        self.filters.iter().any(|f| f.id() == id)
    }

    /// An ID no other filter has, also none deleted before.
    fn new_id(&self) -> String {
        let ms = sysdirs::clock::now().duration_since(sysdirs::clock::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        (ms..).map(|n| format!("my-{n:x}")).find(|id| !self.own(id)).unwrap_or_default()
    }
}

impl Chosen {
    pub fn to_json(&self) -> Value {
        json!({ "id": self.id, "columns": self.columns, "text": self.text })
    }

    pub fn from_json(v: &Value) -> Option<Self> {
        let columns = v.get("columns").and_then(Value::as_array).map(|a| a.iter().filter_map(|c| Some(c.as_str()?.to_string())).collect()).unwrap_or_default();
        Some(Chosen { id: v.get("id")?.as_str()?.to_string(), columns, text: v.get("text").and_then(Value::as_bool).unwrap_or(false) })
    }
}

impl State {
    /// The columns of the chosen filter as they are now.
    pub fn columns(&self) -> Option<&[String]> {
        self.chosen.as_ref().map(|c| c.columns.as_slice())
    }

    fn chosen_filter(&self) -> Option<SavedFilter> {
        self.list.get(&self.chosen.as_ref()?.id)
    }
}

impl LibraryView {
    // ───────────────────────────────────────────── remembering

    /// The chosen filter for the remembered view.
    pub(super) fn my_filter_chosen(&self) -> Option<Chosen> {
        let mut c = self.my_filters.chosen.clone()?;
        let f = self.my_filters.chosen_filter()?;
        c.text = !f.text().is_empty() && f.text() == self.filter.text.trim();
        Some(c)
    }

    /// At startup, after the filters of the view: the list, the chosen filter with its columns and its search text.
    pub(super) fn restore_my_filters(&mut self, chosen: Option<Chosen>) {
        self.my_filters.list = List::from_json(&library::settings::value(KEY));
        self.take_chosen(chosen);
    }

    fn take_chosen(&mut self, chosen: Option<Chosen>) {
        self.my_filters.chosen = chosen.filter(|c| self.my_filters.list.get(&c.id).is_some()).map(|c| Chosen { columns: known(&c.columns), ..c });
        if let Some(f) = self.my_filters.chosen_filter().filter(|_| self.my_filters.chosen.as_ref().is_some_and(|c| c.text)) {
            self.filter.text = f.text().to_string();
        }
        self.my_filter_columns_to_facets();
        self.refilter = true;
    }

    fn save_my_filters(&self) {
        // (one shared settings file, parallel tests)
        if !cfg!(test) {
            super::library_view_memory::save(KEY, self.my_filters.list.to_json());
        }
    }

    // ───────────────────────────────────────────── the columns

    /// The column filters show the columns of the chosen filter, else the usual ones.
    pub(super) fn my_filter_columns_to_facets(&mut self) {
        if let Some(f) = &mut self.facets {
            f.set_own_columns(self.my_filters.columns());
        }
    }

    /// A column of the chosen filter was swapped, added or taken away (`own`: how they are now).
    pub(super) fn my_filter_columns_changed(&mut self, own: Option<Vec<String>>) {
        if let (Some(c), Some(own)) = (&mut self.my_filters.chosen, own) {
            c.columns = own;
        }
    }

    /// The column values of the chosen filter: they stay chosen also where no photo has them.
    pub(super) fn my_filter_keeps(&self) -> columns::Remembered {
        self.my_filters.chosen_filter().map(|f| f.values().columns).unwrap_or_default()
    }

    // ───────────────────────────────────────────── choosing

    /// Is the chosen filter no longer as it was saved? One without values only by its columns.
    fn my_filter_modified(&self) -> bool {
        let (Some(c), Some(f)) = (&self.my_filters.chosen, self.my_filters.chosen_filter()) else { return false };
        c.columns != f.columns() || f.has_values() && (f.text() != self.filter.text.trim() || !same(&f.values(), &self.filter_state()))
    }

    /// Name of the chosen filter while exactly its values are what filters.
    pub(super) fn my_filter_in_force(&self) -> Option<String> {
        self.my_filters.chosen_filter().filter(|f| f.has_values() && !self.my_filter_modified()).map(|f| f.name().to_string())
    }

    /// Choose a filter: its columns show; if it has values, they replace all filters.
    pub(super) fn choose_my_filter(&mut self, id: &str) {
        let Some(f) = self.my_filters.list.get(id) else { return };
        self.my_filters.chosen = Some(Chosen { id: id.to_string(), columns: f.columns(), text: false });
        if f.has_values() {
            let values = f.values();
            self.filter.text = f.text().to_string();
            self.set_filter_state(&values, &values.columns);
        }
        self.my_filter_columns_to_facets();
        self.refilter = true;
    }

    /// Back to the usual columns; the values of the filter go with it.
    fn leave_my_filter(&mut self) {
        let had_values = self.my_filters.chosen_filter().is_some_and(|f| f.has_values());
        self.my_filters.chosen = None;
        if had_values {
            self.filter.text.clear();
            self.set_filter_state(&FilterState::default(), &Default::default());
        }
        self.my_filter_columns_to_facets();
        self.refilter = true;
    }

    /// All filters were cleared: a chosen one with values is no longer in force, one of columns stays.
    pub(super) fn my_filter_values_cleared(&mut self) {
        if self.my_filters.chosen_filter().is_some_and(|f| f.has_values()) {
            self.my_filters.chosen = None;
            self.my_filter_columns_to_facets();
        }
    }

    // ───────────────────────────────────────────── changing the list

    /// Take another list (also for ⌘Z); a chosen filter that is gone leaves the filters as they are.
    pub(super) fn put_my_filters(&mut self, list: List) {
        self.my_filters.list = list;
        if self.my_filters.chosen_filter().is_none() && self.my_filters.chosen.take().is_some() {
            self.my_filter_columns_to_facets();
        }
        self.save_my_filters();
    }

    /// One change of the list as a step of ⌘Z.
    fn change_my_filters(&mut self, label: String, f: impl FnOnce(&mut List)) {
        let before = self.my_filters.list.clone();
        let mut list = before.clone();
        f(&mut list);
        if list != before {
            self.put_my_filters(list);
            self.manage.push(library_manage::Undo::MyFilters { label, before });
        }
    }

    /// Save a new filter and choose it.
    fn add_my_filter(&mut self, name: &str, ids: &[String], f: &FilterState, text: &str) {
        let id = self.my_filters.list.new_id();
        let new = SavedFilter::new(&id, name, ids, f, text);
        self.change_my_filters(crate::trf!("Filter „{a}“ sichern", a = name), |l| l.filters.push(new));
        self.choose_my_filter(&id);
    }

    /// "Änderungen sichern": the chosen filter becomes what shows now.
    fn save_my_filter_changes(&mut self) {
        let (Some(c), Some(f)) = (self.my_filters.chosen.clone(), self.my_filters.chosen_filter()) else { return };
        let (values, text) = if f.has_values() { (self.filter_state(), self.filter.text.trim().to_string()) } else { Default::default() };
        self.change_my_filters(crate::trf!("Änderungen in „{a}“ sichern", a = f.name()), |l| {
            if let Some(f) = l.filters.iter_mut().find(|f| f.id() == c.id) {
                f.set(&c.columns, &values, &text);
            }
        });
    }

    /// Test aid, keys of `GRAINEO_LIBRARY_TEST`. `true`: it was one of these.
    pub(super) fn my_filters_test(&mut self, key: &str, value: &str) -> bool {
        match key {
            "myfilter" => {
                self.facets_now();
                let list = &self.my_filters.list;
                let id = list.filters.iter().chain(&list.supplied()).find(|f| f.name() == value).map(|f| f.id().to_string());
                match id {
                    Some(id) => self.choose_my_filter(&id),
                    None => crate::log(&format!("test aid: no saved filter {value:?}")),
                }
            }
            "mycolumns" => {
                self.facets_now();
                let ids: Vec<String> = value.split(',').map(|v| v.trim().to_string()).collect();
                if let Some(c) = &mut self.my_filters.chosen {
                    c.columns = known(&ids);
                }
                self.my_filter_columns_to_facets();
            }
            "savemyfilter" => {
                self.facets_now();
                let ids = self.my_filters.columns().map(<[String]>::to_vec).or_else(|| self.facets.as_ref().map(|f| f.columns_on_screen())).unwrap_or_default();
                let (values, text) = (self.filter_state(), self.filter.text.trim().to_string());
                self.add_my_filter(value, &ids, &values, &text);
            }
            "myfilters" => match value {
                "menu" => self.my_filters.open_menu = true,
                "save" => self.ask_save_my_filter(),
                _ => self.manage_my_filters(),
            },
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
#[path = "my_filters_test.rs"]
mod tests;
