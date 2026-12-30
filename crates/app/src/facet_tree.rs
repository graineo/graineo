//! A filter column as a foldable tree (keywords, places): ▸/▾ in front of values with children, the fold state kept
//! across rebuilds and restarts ([`OpenSet`]), a search that opens the parents of its hits and marks the hits. The
//! counts are those of the filter (photos with the value or one below it, [`super::Facets::apply`]).
//!
//! Rows keep the fixed row height of the other columns; folding only changes which rows the fixed-height list
//! shows (nothing around it moves).

use std::collections::{BTreeSet, HashSet};
use std::hash::Hash;
use std::sync::Mutex;

use eframe::egui;

use crate::lr;

/// What names a value in the settings (a keyword id, the path of a place).
pub trait OpenId: Clone + Ord + Hash + Into<serde_json::Value> {
    fn read(v: &serde_json::Value) -> Option<Self>;
}

impl OpenId for i64 {
    fn read(v: &serde_json::Value) -> Option<i64> {
        v.as_i64()
    }
}

impl OpenId for String {
    fn read(v: &serde_json::Value) -> Option<String> {
        v.as_str().map(str::to_string)
    }
}

/// The open values of a tree, loaded once from the settings and remembered there.
pub struct OpenSet<T> {
    settings_key: &'static str,
    open: Mutex<Option<HashSet<T>>>,
}

impl<T: OpenId> OpenSet<T> {
    pub const fn new(settings_key: &'static str) -> Self {
        Self { settings_key, open: Mutex::new(None) }
    }

    fn with<R>(&self, f: impl FnOnce(&mut HashSet<T>) -> R) -> R {
        let mut g = self.open.lock().unwrap_or_else(|e| e.into_inner());
        f(g.get_or_insert_with(|| library::settings::value(self.settings_key).as_array().map(|v| v.iter().filter_map(T::read).collect()).unwrap_or_default()))
    }

    pub fn is_open(&self, id: &T) -> bool {
        self.with(|s| s.contains(id))
    }

    /// Open or close values and remember it (settings, survives a restart).
    pub fn set(&self, ids: &[T], open: bool) {
        let list = self.with(|s| {
            for id in ids {
                if open {
                    s.insert(id.clone());
                } else {
                    s.remove(id);
                }
            }
            let mut v: Vec<T> = s.iter().cloned().collect();
            v.sort_unstable();
            v
        });
        library::settings::set(self.settings_key, serde_json::Value::Array(list.into_iter().map(Into::into).collect()));
    }
}

/// A row of the tree as shown.
#[derive(Clone, Debug, PartialEq)]
pub struct TreeRow {
    pub value: u32,
    pub count: usize,
    /// 0 = top level
    pub depth: usize,
    pub has_children: bool,
    pub open: bool,
    /// matches the column search (with a search: rows shown only as parents of a hit are not)
    pub hit: bool,
}

/// The visible rows of the column. `numbers`: (value, count) in tree order (parents before their children);
/// `chain(v)`: v with its parents from the top; `open(v)`: the term is open. With a search (`hits`), exactly the hits
/// and their parents are shown, the parents open whatever their stored state.
pub fn visible_rows(numbers: &[(u32, usize)], chain: &dyn Fn(u32) -> Vec<u32>, open: &dyn Fn(u32) -> bool, hits: Option<&HashSet<u32>>, no_value: u32) -> Vec<TreeRow> {
    let present: HashSet<u32> = numbers.iter().map(|x| x.0).collect();
    // terms with a child in the list
    let mut parents: HashSet<u32> = HashSet::new();
    let chains: Vec<Vec<u32>> = numbers.iter().map(|(v, _)| if *v == no_value { vec![*v] } else { chain(*v) }).collect();
    for c in &chains {
        if c.len() > 1 {
            if let Some(p) = c.get(c.len() - 2) {
                if present.contains(p) {
                    parents.insert(*p);
                }
            }
        }
    }
    let shown: Option<HashSet<u32>> = hits.map(|h| {
        let mut s: HashSet<u32> = HashSet::new();
        for (c, (v, _)) in chains.iter().zip(numbers) {
            if h.contains(v) {
                s.extend(c.iter().copied());
            }
        }
        s
    });
    let mut out = Vec::new();
    for (c, &(v, count)) in chains.iter().zip(numbers) {
        let depth = c.len().saturating_sub(1);
        let visible = match &shown {
            Some(s) => s.contains(&v),
            None => c[..depth].iter().all(|p| open(*p)),
        };
        if !visible {
            continue;
        }
        let has_children = parents.contains(&v);
        let is_open = match &shown {
            // searching: a parent of a hit is open (its hit children show)
            Some(s) => has_children && numbers.iter().zip(&chains).any(|((w, _), wc)| *w != v && wc.contains(&v) && s.contains(w)),
            None => has_children && open(v),
        };
        out.push(TreeRow { value: v, count, depth, has_children, open: is_open, hit: hits.map_or(true, |h| h.contains(&v)) });
    }
    out
}

/// Tooltips of the triangle (translated).
#[derive(Clone, Copy)]
pub struct ArrowTips {
    pub open: &'static str,
    pub close: &'static str,
}

/// What happened in the tree.
pub enum Event {
    /// the name was clicked (select as in the other columns)
    Select(u32, egui::Modifiers),
    /// the triangle was clicked; `branch`: with ⌥, the whole branch below too
    Toggle(u32, bool),
}

/// Indentation per level.
const INDENT: f32 = 10.0;
/// Width of the triangle.
const ARROW_W: f32 = 10.0;

/// Draw the rows (only those in view are made). `name_of(row)` the shown name, `tip_of(row)` the tooltip of the
/// name (empty: none), `arrow_tips` those of the triangle, `menu` the context menu of a row.
pub fn show(
    ui: &mut egui::Ui,
    salt: (&str, usize),
    rows: &[TreeRow],
    name_of: &dyn Fn(&TreeRow) -> String,
    tip_of: &dyn Fn(&TreeRow) -> String,
    arrow_tips: ArrowTips,
    selection: &BTreeSet<u32>,
    mut menu: Option<&mut dyn FnMut(&egui::Response, u32)>,
) -> Option<Event> {
    let mut event = None;
    let row_h = super::ROW_H;
    egui::ScrollArea::vertical().id_salt(salt).auto_shrink([false; 2]).show_rows(ui, row_h, rows.len(), |ui, range| {
        for i in range {
            let row = &rows[i];
            let is_on = selection.contains(&row.value);
            let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), egui::Sense::click());
            let arrow = egui::Rect::from_min_size(egui::pos2(r.left() + 2.0 + row.depth as f32 * INDENT, r.top()), egui::vec2(ARROW_W, row_h));
            let over_arrow = row.has_children && resp.hover_pos().is_some_and(|p| arrow.contains(p));
            let p = ui.painter();
            super::paint_row_ground(p, r, is_on, resp.hovered() && !over_arrow);
            let dim = row.count == 0 || !row.hit;
            let color = super::row_text(dim, is_on, resp.hovered());
            let font = egui::FontId::proportional(10.5);
            if row.has_children {
                let c = if over_arrow { crate::lr::TEXT_STRONG() } else { crate::lr::gray(0x8a) };
                // the same triangle as the collection tree of the left panel
                let m = arrow.center();
                let pts = if row.open { vec![m + egui::vec2(-3.5, -2.0), m + egui::vec2(3.5, -2.0), m + egui::vec2(0.0, 2.5)] } else { vec![m + egui::vec2(-2.0, -3.5), m + egui::vec2(2.5, 0.0), m + egui::vec2(-2.0, 3.5)] };
                p.add(egui::Shape::convex_polygon(pts, c, egui::Stroke::NONE));
            }
            let right = r.right() - super::ROW_PAD;
            let count_color = super::row_count(is_on);
            let count_galley = p.layout_no_wrap(crate::library_ui::thousands(row.count), font.clone(), count_color);
            let space = egui::Rect::from_min_max(egui::pos2(arrow.right() + 2.0, r.top()), egui::pos2(right - count_galley.size().x - 4.0, r.bottom()));
            let name = name_of(row);
            let name_galley = lr::elided_line(p, &name, font, color, space.width().max(0.0));
            let shortened = name_galley.elided;
            let name_pos = egui::pos2(space.left(), r.center().y - name_galley.size().y / 2.0);
            let name_w = name_galley.size().x;
            p.with_clip_rect(space).galley(name_pos, name_galley, color);
            // a hit of the column search is underlined (its parents shown only for context are dimmed)
            if row.hit && !dim && ui.data(|d| d.get_temp::<bool>(egui::Id::unique((salt.0, salt.1, "searching")))).unwrap_or(false) {
                let y = r.bottom() - 2.5;
                p.with_clip_rect(space).line_segment([egui::pos2(name_pos.x, y), egui::pos2(name_pos.x + name_w, y)], egui::Stroke::new(1.0, crate::lr::gray(0xb0)));
            }
            p.galley(egui::pos2(right - count_galley.size().x, r.center().y - count_galley.size().y / 2.0), count_galley, count_color);
            if over_arrow {
                let tip = if row.open { arrow_tips.close } else { arrow_tips.open };
                lr::hover_tip(ui, &resp, tip);
            } else {
                let tip = tip_of(row);
                lr::truncated_tip(ui, &resp, &name, shortened, (!tip.is_empty()).then_some(tip.as_str()));
            }
            if let Some(m) = menu.as_mut() {
                m(&resp, row.value);
            }
            if resp.clicked() {
                let mods = ui.input(|i| i.modifiers);
                let on_arrow = row.has_children && resp.interact_pointer_pos().is_some_and(|p| arrow.contains(p));
                event = Some(if on_arrow { Event::Toggle(row.value, mods.alt) } else { Event::Select(row.value, mods) });
            }
        }
    });
    event
}

/// Mark the list as searching (hits are underlined); called before [`show`].
pub fn set_searching(ui: &egui::Ui, salt: (&str, usize), on: bool) {
    ui.data_mut(|d| d.insert_temp(egui::Id::unique((salt.0, salt.1, "searching")), on));
}

impl super::Facets {
    /// A value with its parents, from the top down (columns that are trees).
    pub(super) fn chain(&self, k: usize, v: u32) -> Vec<u32> {
        match k {
            super::PLACE_COL => self.places.chain(v),
            _ => self.kw_chain(v),
        }
    }

    /// Column `k` as a tree: search field and rows. `is_open`: by value; `menu`: context menu of a row. A click on a
    /// name selects as in the other columns (first return value: the selection changed); a click on a triangle
    /// returns the values to fold (with ⌥ the whole branch).
    pub(super) fn tree_column(
        &mut self,
        ui: &mut egui::Ui,
        k: usize,
        w: f32,
        is_open: &dyn Fn(u32) -> bool,
        tip_of: &dyn Fn(&Self, &TreeRow) -> String,
        arrow_tips: ArrowTips,
        menu: Option<&mut dyn FnMut(&egui::Response, u32)>,
    ) -> (bool, Vec<u32>) {
        let salt = ("bib-facette", k);
        let id = ui.scope_id().with(("bib-facette-suche", k));
        super::column_search(ui, &mut self.search[k], id, w);
        ui.add_space(super::COLUMN_GAP);
        let pattern = self.search[k].trim().to_lowercase();
        // selected values stay visible so they can be deselected
        let hits: Option<HashSet<u32>> =
            (!pattern.is_empty()).then(|| self.numbers[k].iter().map(|x| x.0).filter(|v| self.selection[k].contains(v) || self.display_name(k, *v).to_lowercase().contains(&pattern)).collect());
        let rows = visible_rows(&self.numbers[k], &|v| self.chain(k, v), is_open, hits.as_ref(), super::NO_VALUE);
        set_searching(ui, salt, hits.is_some());
        match show(ui, salt, &rows, &|r| self.display_name(k, r.value), &|r| tip_of(self, r), arrow_tips, &self.selection[k], menu) {
            None => (false, Vec::new()),
            Some(Event::Toggle(v, false)) => (false, vec![v]),
            // ⌥: the whole branch below opens or closes with it
            Some(Event::Toggle(v, true)) => {
                let below = (0..self.names[k].len() as u32).filter(|x| *x != v && self.chain(k, *x).contains(&v));
                (false, std::iter::once(v).chain(below).collect())
            }
            Some(Event::Select(value, mods)) => {
                let order: Vec<u32> = rows.iter().map(|r| r.value).collect();
                super::list_click(&mut self.selection[k], &order, &mut self.anchor[k], value, mods);
                (true, Vec::new())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tree Orte › Italien › Rom, Orte › Paris, Personen › Paris, Hund (values 0…5).
    fn tree() -> (Vec<(u32, usize)>, impl Fn(u32) -> Vec<u32>) {
        let parent = |v: u32| -> Option<u32> {
            match v {
                1 => Some(0),
                2 => Some(1),
                3 => Some(0),
                5 => Some(4),
                _ => None,
            }
        };
        let chain = move |v: u32| {
            let mut c = vec![v];
            let mut cur = parent(v);
            while let Some(p) = cur {
                c.push(p);
                cur = parent(p);
            }
            c.reverse();
            c
        };
        // tree order: Orte, Italien, Rom, Paris (Orte), Personen, Paris (Personen), Hund
        (vec![(0, 9), (1, 4), (2, 3), (3, 5), (4, 2), (5, 2), (6, 7)], chain)
    }

    #[test]
    fn closed_terms_hide_their_children_and_open_ones_show_them() {
        let (numbers, chain) = tree();
        let closed = visible_rows(&numbers, &chain, &|_| false, None, u32::MAX);
        assert_eq!(closed.iter().map(|r| r.value).collect::<Vec<_>>(), vec![0, 4, 6]);
        assert!(closed[0].has_children && !closed[0].open && !closed[2].has_children);
        let open = visible_rows(&numbers, &chain, &|v| v == 0, None, u32::MAX);
        assert_eq!(open.iter().map(|r| (r.value, r.depth)).collect::<Vec<_>>(), vec![(0, 0), (1, 1), (3, 1), (4, 0), (6, 0)]);
        assert!(open[1].has_children && !open[1].open, "Italien has Rom below, still closed");
    }

    #[test]
    fn search_opens_the_parents_of_its_hits() {
        let (numbers, chain) = tree();
        // "Paris": both hits with their parents, everything else hidden, parents open but not hits
        let hits = HashSet::from([3, 5]);
        let rows = visible_rows(&numbers, &chain, &|_| false, Some(&hits), u32::MAX);
        assert_eq!(rows.iter().map(|r| (r.value, r.hit, r.open)).collect::<Vec<_>>(), vec![(0, false, true), (3, true, false), (4, false, true), (5, true, false)]);
        // "Rom": two levels opened, Paris below Orte hidden
        let hits = HashSet::from([2]);
        let rows = visible_rows(&numbers, &chain, &|_| false, Some(&hits), u32::MAX);
        assert_eq!(rows.iter().map(|r| r.value).collect::<Vec<_>>(), vec![0, 1, 2]);
    }
}
