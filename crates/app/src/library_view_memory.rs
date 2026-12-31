//! Remembers the library's view across restarts: sort order and direction, thumbnail size, whether the filter block
//! with the metadata columns is open, and the active filters (flags, minimum stars, labels, merged photos only, the
//! values chosen in the metadata columns; since 1.7). One global value `libraryView` in
//! `settings.json` (not per folder or collection: the order the user picked stays when switching sources, which is
//! what one expects after a restart). The search text is not kept: a restart starts without a search – except the one
//! of a saved filter that was chosen ([`super::my_filters`], which stores its filters in the form of [`FilterState`]).
//!
//! Written only when the value changed and no mouse button is held (a slider drag writes once at the end),
//! on a background thread so the UI never waits for the file.

use super::{my_filters::Chosen, LibraryView, SortOrder};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::Mutex;

const KEY: &str = "libraryView";
pub(super) const CELL_MIN: f32 = 110.0;
pub(super) const CELL_MAX: f32 = 380.0;
/// Step of the keys − and + (preview size).
pub(super) const CELL_STEP: f32 = 20.0;

/// The active filters without the search text: a part of the remembered view, and what a saved filter holds.
#[derive(Clone, PartialEq, Debug, Default)]
pub(super) struct FilterState {
    /// flag bits (`FLAG_*`), minimum stars, label bits, kinds of merged photos (`MERGED_*`), file types (`FILE_*`)
    pub flags: u8,
    pub stars_min: u8,
    pub labels: u8,
    pub merged: u8,
    pub file_type: u8,
    /// values chosen in the metadata columns, by name (`Facets::remember`)
    pub columns: crate::library_filter::Remembered,
}

impl FilterState {
    /// Put the filters into `out`, under the keys [`Self::merged`] reads.
    pub fn write(&self, out: &mut Map<String, Value>) {
        let pairs = |v: &[(usize, String)], columns: std::ops::Range<usize>| -> Value { Value::Array(v.iter().filter(|(k, _)| columns.contains(k)).map(|(k, n)| json!([k, n])).collect()) };
        const KNOWN: usize = crate::library_filter::COLUMNS_BEFORE_1_12_3;
        for (k, v) in [
            ("flags", json!(self.flags)),
            ("starsMin", json!(self.stars_min)),
            ("labels", json!(self.labels)),
            ("mergedKinds", json!(self.merged)),
            // what a version before 1.13 reads: every merged photo
            ("hdrOnly", json!(self.merged != 0)),
            ("fileType", json!(self.file_type)),
            ("columnValues", pairs(&self.columns.0, 0..KNOWN)),
            // apart: a version before 1.12.3 stops at a column it does not know
            ("newColumnValues", pairs(&self.columns.0, KNOWN..usize::MAX)),
            ("columnRanges", pairs(&self.columns.1, 0..usize::MAX)),
        ] {
            out.insert(k.into(), v);
        }
    }

    /// Fills in what `v` holds; missing or broken parts keep the value of `self`.
    pub fn merged(&self, v: &Value) -> Self {
        let small = |k: &str, max: u64, d: u8| v.get(k).and_then(Value::as_u64).map_or(d, |x| x.min(max) as u8);
        let pairs = |k: &str, d: &[(usize, String)]| -> Vec<(usize, String)> {
            match v.get(k).and_then(Value::as_array) {
                Some(a) => a.iter().filter_map(pair).collect(),
                None => d.to_vec(),
            }
        };
        FilterState {
            flags: small("flags", 7, self.flags),
            stars_min: small("starsMin", 5, self.stars_min),
            labels: small("labels", 0xff, self.labels),
            // before 1.13 one switch stood for all merged photos
            merged: match v.get("hdrOnly").and_then(Value::as_bool) {
                Some(on) if v.get("mergedKinds").is_none() => if on { super::MERGED_ALL } else { 0 },
                _ => small("mergedKinds", super::MERGED_ALL as u64, self.merged),
            },
            file_type: small("fileType", 7, self.file_type),
            columns: ([pairs("columnValues", &self.columns.0), pairs("newColumnValues", &[])].concat(), pairs("columnRanges", &self.columns.1)),
        }
    }
}

/// A stored column value: `[column, name]`.
pub(super) fn pair(p: &Value) -> Option<(usize, String)> {
    let p = p.as_array()?;
    Some((p.first()?.as_u64()? as usize, p.get(1)?.as_str()?.to_string()))
}

/// The remembered part of the view.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct ViewState {
    pub sort: SortOrder,
    pub reversed: bool,
    pub cell_size: f32,
    pub columns_open: bool,
    pub filter: FilterState,
    /// the chosen saved filter with its columns as they are now
    pub my_filter: Option<Chosen>,
    /// jump bar in place of the grid's scroll bar (grid_jump_bar.rs; key `timelineOn` stays)
    pub timeline: bool,
    /// group dividers in the grid (grid_rows.rs)
    pub dividers: bool,
    /// the story band of the own sequence (grid_story_band.rs, key `narrativeBand`)
    pub band: bool,
}

impl SortOrder {
    /// Key in `settings.json`; a text field as `field:<key of the catalogue>` (1.9.1).
    fn key(self) -> String {
        match self {
            SortOrder::CaptureTime => "captureTime".into(),
            SortOrder::Name => "name".into(),
            SortOrder::Stars => "stars".into(),
            SortOrder::Aesthetic => "aesthetic".into(),
            SortOrder::Own => "own".into(),
            SortOrder::Field(id) => format!("field:{}", library::meta_fields::def(id).key),
        }
    }
    /// The order of a key; an unknown one (an older or newer version, a field no longer sortable): `None`, the
    /// caller keeps the capture time.
    pub(super) fn from_key(k: &str) -> Option<Self> {
        Some(match k {
            "captureTime" => SortOrder::CaptureTime,
            "name" => SortOrder::Name,
            "stars" => SortOrder::Stars,
            "aesthetic" => SortOrder::Aesthetic,
            "own" => SortOrder::Own,
            _ => {
                let id = library::meta_fields::by_key(k.strip_prefix("field:")?)?;
                return library::meta_fields::def(id).sortable().then_some(SortOrder::Field(id));
            }
        })
    }
}

impl ViewState {
    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        self.filter.write(&mut out);
        for (k, v) in [
            ("sort", json!(self.sort.key())),
            ("reversed", json!(self.reversed)),
            ("cellSize", json!(self.cell_size.round())),
            ("columnsOpen", json!(self.columns_open)),
            ("myFilter", self.my_filter.as_ref().map_or(Value::Null, Chosen::to_json)),
            ("timelineOn", json!(self.timeline)),
            ("monthDividers", json!(self.dividers)),
            ("narrativeBand", json!(self.band)),
        ] {
            out.insert(k.into(), v);
        }
        Value::Object(out)
    }

    /// Fills in what `v` holds; missing or broken parts keep the value of `self`.
    pub fn merged(&self, v: &Value) -> Self {
        ViewState {
            // an unknown order (older or newer version): the capture time
            sort: v.get("sort").and_then(Value::as_str).map_or(self.sort, |k| SortOrder::from_key(k).unwrap_or(SortOrder::CaptureTime)),
            reversed: v.get("reversed").and_then(Value::as_bool).unwrap_or(self.reversed),
            cell_size: v.get("cellSize").and_then(Value::as_f64).map_or(self.cell_size, |c| (c as f32).clamp(CELL_MIN, CELL_MAX)),
            columns_open: v.get("columnsOpen").and_then(Value::as_bool).unwrap_or(self.columns_open),
            filter: self.filter.merged(v),
            my_filter: v.get("myFilter").map_or(self.my_filter.clone(), Chosen::from_json),
            timeline: v.get("timelineOn").and_then(Value::as_bool).unwrap_or(self.timeline),
            dividers: v.get("monthDividers").and_then(Value::as_bool).unwrap_or(self.dividers),
            band: v.get("narrativeBand").and_then(Value::as_bool).unwrap_or(self.band),
        }
    }
}

/// Latest values waiting to be written, by key; the writer holds the lock while writing, so the last change always wins.
static PENDING: Mutex<BTreeMap<&'static str, Value>> = Mutex::new(BTreeMap::new());

/// Write a value to the settings in the background.
pub(super) fn save(key: &'static str, v: Value) {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).insert(key, v);
    sysdirs::thread::background("view-memory", || {
        let mut p = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        while let Some((key, v)) = p.pop_first() {
            library::settings::set(key, v);
        }
    });
}

impl LibraryView {
    /// The filters as they are now.
    pub(super) fn filter_state(&self) -> FilterState {
        // the column selection: from the built filters, or the one waiting for them (also the remembered one at the
        // start, until the filters are there)
        let columns = match (&self.facets, &self.facets_job, &self.facets_startup) {
            (Some(f), ..) => f.remember(),
            (None, Some(j), _) => j.remembered.clone(),
            (None, None, Some(r)) => r.clone(),
            _ => Default::default(),
        };
        let f = &self.filter;
        FilterState { flags: f.flags, stars_min: f.stars_min, labels: f.labels, merged: f.merged, file_type: f.file_type, columns }
    }

    /// Set the filters; column values of `keep` stay chosen even if no photo has them (`Facets::restore_keeping`).
    pub(super) fn set_filter_state(&mut self, s: &FilterState, keep: &crate::library_filter::Remembered) {
        let f = &mut self.filter;
        (f.flags, f.stars_min, f.labels, f.merged, f.file_type) = (s.flags, s.stars_min, s.labels, s.merged, s.file_type);
        // the column values: into the filters being built (or already there), else kept for their first build
        if let Some(f) = self.facets.as_mut() {
            f.reset();
            f.restore_keeping(&s.columns, keep);
        } else if let Some(j) = self.facets_job.as_mut() {
            j.remembered = s.columns.clone();
        } else {
            self.facets_startup = Some(s.columns.clone()).filter(|c| !c.0.is_empty() || !c.1.is_empty());
        }
        self.refilter = true;
    }

    pub(super) fn view_state(&self) -> ViewState {
        ViewState {
            sort: self.sort_order,
            reversed: self.sort_reversed,
            cell_size: self.cell_size,
            columns_open: self.columns_open,
            filter: self.filter_state(),
            my_filter: self.my_filter_chosen(),
            timeline: self.jump_bar.on,
            dividers: self.group_dividers,
            band: self.story_band,
        }
    }

    /// At startup: take the remembered view (before the test aid, which may override it).
    /// Off in tests (one shared settings file, parallel tests), as `panel_memory.rs`.
    pub(super) fn restore_view(&mut self) {
        if cfg!(test) {
            return;
        }
        let saved = library::settings::value(KEY);
        let mut s = self.view_state().merged(&saved);
        // never chosen (key `timelineOn`; the former `timeline` was written for everyone): the timeline is on by itself (a deliberate "off" is saved as `false` and stays)
        if saved.get("timelineOn").and_then(Value::as_bool).is_none() {
            s.timeline = true;
        }
        (self.sort_order, self.sort_reversed, self.cell_size, self.columns_open) = (s.sort, s.reversed, s.cell_size, s.columns_open);
        // the test aid switches it on for its run as well
        self.jump_bar.on |= s.timeline;
        self.group_dividers = s.dividers;
        self.story_band = s.band;
        self.set_filter_state(&s.filter, &Default::default());
        self.restore_my_filters(s.my_filter.clone());
        self.remembered_view = Some(s);
        self.refilter = true;
    }

    /// Once per frame: write the view when it changed (not while the mouse is down, e.g. during a slider drag).
    pub(super) fn remember_view(&mut self, ctx: &eframe::egui::Context) {
        if self.remembered_view.is_none() || ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        let s = self.view_state();
        if self.remembered_view.as_ref() == Some(&s) {
            return;
        }
        save(KEY, s.to_json());
        self.remembered_view = Some(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT: ViewState = ViewState { sort: SortOrder::CaptureTime, reversed: false, cell_size: 180.0, columns_open: true, filter: FilterState { flags: 0, stars_min: 0, labels: 0, merged: 0, file_type: 0, columns: (Vec::new(), Vec::new()) }, my_filter: None, timeline: false, dividers: true, band: false };

    #[test]
    fn view_state_round_trip() {
        let s = ViewState { sort: SortOrder::Name, reversed: true, cell_size: 290.0, columns_open: true, ..DEFAULT };
        assert_eq!(DEFAULT.merged(&s.to_json()), s);
        // the active filters too (flags, stars, labels, merged only, column values and ranges)
        let s = ViewState { filter: FilterState { flags: 5, stars_min: 3, labels: 0b10010, merged: 2, file_type: 3, columns: (vec![(0, "Canon EOS RP".into()), (2, "\u{0}ohne".into()), (14, "FR\u{1}France".into())], vec![(1, "f2.8".into())]) }, my_filter: Some(Chosen { id: "date".into(), columns: vec!["year".into()], text: true }), ..DEFAULT };
        assert_eq!(DEFAULT.merged(&s.to_json()), s);
        let s = ViewState { sort: SortOrder::Stars, timeline: true, dividers: false, band: true, ..DEFAULT };
        assert_eq!(DEFAULT.merged(&s.to_json()), s);
        // one switch for HDR and focus stacks before 1.13: it stays on for both
        for (old, new) in [(true, super::super::MERGED_ALL), (false, 0)] {
            assert_eq!(DEFAULT.merged(&json!({ "hdrOnly": old })).filter.merged, new);
        }
        // through text, as in settings.json
        let text = serde_json::to_string_pretty(&json!({ KEY: s.to_json() })).unwrap();
        let back: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(DEFAULT.merged(&back[KEY]), s);
    }

    /// 1.9.1: a text field as order; an unknown or no longer sortable field falls back to the capture time.
    #[test]
    fn sort_by_field_round_trip_and_unknown_keys() {
        use library::meta_fields::FieldId;
        let s = ViewState { sort: SortOrder::Field(FieldId::City), reversed: true, ..DEFAULT };
        assert_eq!(s.to_json()["sort"], "field:city");
        assert_eq!(DEFAULT.merged(&s.to_json()), s);
        let named = ViewState { sort: SortOrder::Name, ..DEFAULT };
        for k in ["field:nonsense", "field:description", "field:gps", "fieldcity", "futureOrder"] {
            assert_eq!(named.merged(&json!({ "sort": k })).sort, SortOrder::CaptureTime, "{k}");
        }
    }

    #[test]
    fn view_state_missing_or_broken_keeps_defaults() {
        assert_eq!(DEFAULT.merged(&Value::Null), DEFAULT);
        assert_eq!(DEFAULT.merged(&json!({ "sort": "nonsense", "reversed": 3, "cellSize": "x", "flags": "a", "columnValues": [[1], "x", ["a", "b"]] })), DEFAULT);
        assert_eq!(DEFAULT.merged(&json!({ "cellSize": 5000 })).cell_size, CELL_MAX);
    }
}
