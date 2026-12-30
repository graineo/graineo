//! Remembers the library's view across restarts: sort order and direction, thumbnail size, whether the filter block
//! with the metadata columns is open, and the active filters (flags, minimum stars, labels, merged photos only, the
//! values chosen in the metadata columns; since 1.7). One global value `libraryView` in
//! `settings.json` (not per folder or collection: the order the user picked stays when switching sources, which is
//! what one expects after a restart). The search text is not kept: a restart starts without a search.
//!
//! Written only when the value changed and no mouse button is held (a slider drag writes once at the end),
//! on a background thread so the UI never waits for the file.

use super::{LibraryView, SortOrder};
use serde_json::{json, Value};
use std::sync::Mutex;

const KEY: &str = "libraryView";
pub(super) const CELL_MIN: f32 = 110.0;
pub(super) const CELL_MAX: f32 = 380.0;
/// Step of the keys − and + (preview size).
pub(super) const CELL_STEP: f32 = 20.0;

/// The remembered part of the view.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct ViewState {
    pub sort: SortOrder,
    pub reversed: bool,
    pub cell_size: f32,
    pub columns_open: bool,
    /// flag bits (`FLAG_*`), minimum stars, label bits, merged photos only
    pub flags: u8,
    pub stars_min: u8,
    pub labels: u8,
    pub hdr: bool,
    /// values chosen in the metadata columns, by name (`Facets::remember`)
    pub columns: crate::library_filter::Remembered,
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
        let pairs = |v: &[(usize, String)], columns: std::ops::Range<usize>| -> Value { Value::Array(v.iter().filter(|(k, _)| columns.contains(k)).map(|(k, n)| json!([k, n])).collect()) };
        const KNOWN: usize = crate::library_filter::COLUMNS_BEFORE_1_12_3;
        json!({
            "sort": self.sort.key(),
            "reversed": self.reversed,
            "cellSize": self.cell_size.round(),
            "columnsOpen": self.columns_open,
            "flags": self.flags,
            "starsMin": self.stars_min,
            "labels": self.labels,
            "hdrOnly": self.hdr,
            "columnValues": pairs(&self.columns.0, 0..KNOWN),
            // apart: a version before 1.12.3 stops at a column it does not know
            "newColumnValues": pairs(&self.columns.0, KNOWN..usize::MAX),
            "columnRanges": pairs(&self.columns.1, 0..usize::MAX),
            "timelineOn": self.timeline,
            "monthDividers": self.dividers,
            "narrativeBand": self.band,
        })
    }

    /// Fills in what `v` holds; missing or broken parts keep the value of `self`.
    pub fn merged(&self, v: &Value) -> Self {
        let small = |k: &str, max: u64, d: u8| v.get(k).and_then(Value::as_u64).map_or(d, |x| x.min(max) as u8);
        let pairs = |k: &str, d: &[(usize, String)]| -> Vec<(usize, String)> {
            match v.get(k).and_then(Value::as_array) {
                Some(a) => a
                    .iter()
                    .filter_map(|p| {
                        let p = p.as_array()?;
                        Some((p.first()?.as_u64()? as usize, p.get(1)?.as_str()?.to_string()))
                    })
                    .collect(),
                None => d.to_vec(),
            }
        };
        ViewState {
            // an unknown order (older or newer version): the capture time
            sort: v.get("sort").and_then(Value::as_str).map_or(self.sort, |k| SortOrder::from_key(k).unwrap_or(SortOrder::CaptureTime)),
            reversed: v.get("reversed").and_then(Value::as_bool).unwrap_or(self.reversed),
            cell_size: v.get("cellSize").and_then(Value::as_f64).map_or(self.cell_size, |c| (c as f32).clamp(CELL_MIN, CELL_MAX)),
            columns_open: v.get("columnsOpen").and_then(Value::as_bool).unwrap_or(self.columns_open),
            flags: small("flags", 7, self.flags),
            stars_min: small("starsMin", 5, self.stars_min),
            labels: small("labels", 0xff, self.labels),
            hdr: v.get("hdrOnly").and_then(Value::as_bool).unwrap_or(self.hdr),
            columns: ([pairs("columnValues", &self.columns.0), pairs("newColumnValues", &[])].concat(), pairs("columnRanges", &self.columns.1)),
            timeline: v.get("timelineOn").and_then(Value::as_bool).unwrap_or(self.timeline),
            dividers: v.get("monthDividers").and_then(Value::as_bool).unwrap_or(self.dividers),
            band: v.get("narrativeBand").and_then(Value::as_bool).unwrap_or(self.band),
        }
    }
}

/// Latest value waiting to be written; the writer holds the lock while writing, so the last change always wins.
static PENDING: Mutex<Option<Value>> = Mutex::new(None);

fn save(v: Value) {
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
    sysdirs::thread::background("view-memory", || {
        let mut p = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = p.take() {
            library::settings::set(KEY, v);
        }
    });
}

impl LibraryView {
    pub(super) fn view_state(&self) -> ViewState {
        // the column selection: from the built filters, or the one waiting for them (also the remembered one at the
        // start, until the filters are there)
        let columns = match (&self.facets, &self.facets_job, &self.facets_startup) {
            (Some(f), ..) => f.remember(),
            (None, Some(j), _) => j.remembered.clone(),
            (None, None, Some(r)) => r.clone(),
            _ => Default::default(),
        };
        ViewState {
            sort: self.sort_order,
            reversed: self.sort_reversed,
            cell_size: self.cell_size,
            columns_open: self.columns_open,
            flags: self.filter.flags,
            stars_min: self.filter.stars_min,
            labels: self.filter.labels,
            hdr: self.filter.hdr,
            columns,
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
        (self.filter.flags, self.filter.stars_min, self.filter.labels, self.filter.hdr) = (s.flags, s.stars_min, s.labels, s.hdr);
        // the test aid switches it on for its run as well
        self.jump_bar.on |= s.timeline;
        self.group_dividers = s.dividers;
        self.story_band = s.band;
        // the column values: into the filters being built (or already there), else kept for their first build
        if !s.columns.0.is_empty() || !s.columns.1.is_empty() {
            if let Some(f) = self.facets.as_mut() {
                f.restore(&s.columns);
            } else if let Some(j) = self.facets_job.as_mut() {
                j.remembered = s.columns.clone();
            } else {
                self.facets_startup = Some(s.columns.clone());
            }
        }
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
        save(s.to_json());
        self.remembered_view = Some(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT: ViewState = ViewState { sort: SortOrder::CaptureTime, reversed: false, cell_size: 180.0, columns_open: true, flags: 0, stars_min: 0, labels: 0, hdr: false, columns: (Vec::new(), Vec::new()), timeline: false, dividers: true, band: false };

    #[test]
    fn view_state_round_trip() {
        let s = ViewState { sort: SortOrder::Name, reversed: true, cell_size: 290.0, columns_open: true, ..DEFAULT };
        assert_eq!(DEFAULT.merged(&s.to_json()), s);
        // the active filters too (flags, stars, labels, merged only, column values and ranges)
        let s = ViewState { flags: 5, stars_min: 3, labels: 0b10010, hdr: true, columns: (vec![(0, "Canon EOS RP".into()), (2, "\u{0}ohne".into()), (14, "FR\u{1}France".into())], vec![(1, "f2.8".into())]), ..DEFAULT };
        assert_eq!(DEFAULT.merged(&s.to_json()), s);
        let s = ViewState { sort: SortOrder::Stars, timeline: true, dividers: false, band: true, ..DEFAULT };
        assert_eq!(DEFAULT.merged(&s.to_json()), s);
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
        assert_eq!(DEFAULT.merged(&json!({ "sort": "nonsense", "reversed": 3, "cellSize": "x", "flags": "a", "columnValues": [[1], "x", ["a", "b"]] })), ViewState { columns: (Vec::new(), Vec::new()), ..DEFAULT });
        assert_eq!(DEFAULT.merged(&json!({ "cellSize": 5000 })).cell_size, CELL_MAX);
    }
}
