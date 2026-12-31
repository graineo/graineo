//! Per-view ownership of tool placement and the selected tool on each side.

use crate::{panel_zones::Side, tool_table, ui_memory, workspace::ToolTab};
use serde_json::{json, Value};

pub(crate) const KEY: &str = "toolPlacement";
/// Task trays added after the first stored placements: missing in a stored value, they join the left rail.
const NEW_LEFT_TASKS: [ToolTab; 1] = [ToolTab::Activity];
/// Trays added after the first stored placements (global, left): missing in a stored value, they join the left rail
/// behind the look.
const NEW_LEFT_TRAYS: [ToolTab; 1] = [ToolTab::History];
#[cfg(test)]
const TOOLS: [ToolTab; 11] = [ToolTab::Order, ToolTab::Info, ToolTab::Edit, ToolTab::FilmLook, ToolTab::History, ToolTab::Crop, ToolTab::Masks, ToolTab::Retouch, ToolTab::Sensor, ToolTab::Versions, ToolTab::Activity];

/// The surfaces that arrange tools. Library and Develop have a tool rail on each side; Darkroom, Print (P5a) and Merge are
/// areas with a home tray of their own on each side ([`LeftHome`], [`RightHome`]) and only the global trays (Look and
/// the tasks) on their left rail: they never borrow another view's arrangement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum View { Library, Develop, Darkroom, Print, Merge }

/// What the left side shows while no tool of the rail is chosen: the home tray of the surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LeftHome { Library, Darkroom, Print, Merge }

/// What the right side of a surface is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RightHome {
    /// the tool rail with the trays of the user's arrangement (Library: Info …, Develop: Edit …)
    Tools,
    /// the darkroom's own tray (print, dodging, recipes)
    Darkroom,
    /// the page overview of Print (shown only with more than one page)
    Pages,
    /// what the merge is made of (border, state)
    Merge,
}

#[allow(dead_code)] // not every view is wired to every method
impl View {
    pub(crate) const ALL: [View; 5] = [View::Library, View::Develop, View::Darkroom, View::Print, View::Merge];

    pub(crate) fn left_home(self) -> LeftHome {
        match self { View::Library | View::Develop => LeftHome::Library, View::Darkroom => LeftHome::Darkroom, View::Print => LeftHome::Print, View::Merge => LeftHome::Merge }
    }

    pub(crate) fn right_home(self) -> RightHome {
        match self { View::Library | View::Develop => RightHome::Tools, View::Darkroom => RightHome::Darkroom, View::Print => RightHome::Pages, View::Merge => RightHome::Merge }
    }

    /// The right side has a tool rail (the user's arrangement); the areas' own right trays have none.
    pub(crate) fn has_right_rail(self) -> bool { self.right_home() == RightHome::Tools }

    /// Library and Develop are arranged by the user (tools move between the sides); an area keeps the global trays on
    /// its left rail and nothing else.
    pub(crate) fn is_area(self) -> bool { matches!(self, View::Darkroom | View::Print | View::Merge) }

    /// The library stands on the left rail of every surface. In Library and Develop it chooses the home tray; in an
    /// area the home is the area's own tray, so a click on the library ends the area and shows the library (as leaving
    /// the area does: its Esc levels and clean-up run first).
    pub(crate) fn library_click_leaves_area(self) -> bool { self.is_area() }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ViewPlacement {
    left_tools: Vec<ToolTab>,
    right_tools: Vec<ToolTab>,
    /// None means the library, which is always on the left.
    left_tool: Option<ToolTab>,
    right_tool: ToolTab,
    left_open: bool,
    focus: Side,
    /// the placement of an area (Darkroom, Print): only the left rail, only global trays, no rearranging
    area: bool,
    /// the library grid: it never holds a photo-only fach (`tool_table::ToolInfo::photo_only`) as the chosen one
    grid: bool,
}

impl ViewPlacement {
    fn default_for(view: View) -> Self {
        let left_tools = vec![ToolTab::FilmLook, ToolTab::History, ToolTab::Activity];
        let right_tools = if view.is_area() { Vec::new() } else { tool_table::ALL.into_iter().filter(|t| !left_tools.contains(t)).collect() };
        Self { left_tools, right_tools, left_tool: None, right_tool: if view == View::Library { ToolTab::Info } else { ToolTab::Edit }, left_open: true, focus: Side::Right, area: view.is_area(), grid: view == View::Library }
    }

    /// May this view hold `tool` as the chosen fach? A photo-only fach (the look) is refused in the library grid.
    pub(crate) fn accepts(&self, tool: ToolTab) -> bool { !(self.grid && tool_table::get(tool).photo_only) && (self.grid || tool != ToolTab::Order) }

    pub(crate) fn side(&self, tool: ToolTab) -> Side {
        if self.left_tools.contains(&tool) { Side::Left } else { Side::Right }
    }

    pub(crate) fn current(&self) -> ToolTab { if self.focus == Side::Left { self.left_tool.unwrap_or(self.right_tool) } else { self.right_tool } }
    pub(crate) fn left_tool(&self) -> Option<ToolTab> { self.left_tool }
    pub(crate) fn right_tool(&self) -> ToolTab { self.right_tool }
    pub(crate) fn left_open(&self) -> bool { self.left_open }
    pub(crate) fn set_left_open(&mut self, open: bool) { self.left_open = open; }

    pub(crate) fn tools(&self, side: Side) -> &[ToolTab] {
        match side { Side::Left => &self.left_tools, Side::Right => &self.right_tools }
    }

    pub(crate) fn move_to(&mut self, tool: ToolTab, side: Side) -> bool {
        if self.side(tool) == side { return true; }
        self.move_before(tool, side, None)
    }

    /// Move to a rail and insert before a tool (or at the end, before the fixed Sensor button).
    pub(crate) fn move_before(&mut self, tool: ToolTab, side: Side, before: Option<ToolTab>) -> bool {
        // an area keeps the global trays on the left and cannot be rearranged
        if self.area { return side == Side::Left && self.left_tools.contains(&tool); }
        if side == Side::Left && !tool_table::get(tool).allow_left { return false; }
        if !tool_table::get(tool).allow_left && self.side(tool) != side { return false; }
        let old_side = self.side(tool);
        self.left_tools.retain(|t| *t != tool);
        self.right_tools.retain(|t| *t != tool);
        let target = match side { Side::Left => &mut self.left_tools, Side::Right => &mut self.right_tools };
        let group = tool_table::get(tool).group;
        let end = target.iter().position(|t| *t == ToolTab::Sensor || (group == tool_table::Group::Trays && tool_table::get(*t).group == tool_table::Group::Tasks)).unwrap_or(target.len());
        let start = if group == tool_table::Group::Tasks { target.iter().position(|t| tool_table::get(*t).group == group).unwrap_or(end) } else { 0 };
        let index = before.and_then(|b| target.iter().position(|t| *t == b)).unwrap_or(end).clamp(start, end);
        target.insert(index, tool);
        // the left rail has one order for every view (`tool_table::LEFT_ORDER`): dropping a tray there picks its side only
        if side == Side::Left { self.sort_left(); }
        if old_side != side {
            if side == Side::Left && self.right_tool == tool { self.right_tool = self.right_fallback(); }
            if side == Side::Right && self.left_tool == Some(tool) { self.left_tool = None; self.focus = Side::Right; }
        }
        true
    }

    /// The left rail in the one order of `tool_table::LEFT_ORDER` (stored older orders, which differed per view, end here).
    fn sort_left(&mut self) { self.left_tools.sort_by_key(|t| tool_table::left_rank(*t)); }

    pub(crate) fn right_fallback(&self) -> ToolTab {
        [ToolTab::Edit, ToolTab::Info, ToolTab::Versions, ToolTab::Crop]
            .into_iter().find(|t| self.side(*t) == Side::Right).expect("modal tools always stay on the right")
    }

    /// A right-side selection that lets the sensor view take precedence over the tool tray.
    pub(crate) fn sensor_anchor(&self) -> ToolTab {
        [ToolTab::Edit, ToolTab::Versions, ToolTab::Masks, ToolTab::Retouch, ToolTab::Crop]
            .into_iter().find(|t| self.side(*t) == Side::Right).expect("modal tools always stay on the right")
    }

    /// Choose `tool` on its side; `false` (nothing changes) when this view cannot hold it (`accepts`).
    pub(crate) fn select(&mut self, tool: ToolTab) -> bool {
        if !self.accepts(tool) { return false; }
        self.focus = self.side(tool);
        match self.focus {
            Side::Left => { self.left_tool = Some(tool); self.left_open = true; }
            Side::Right => self.right_tool = tool,
        }
        true
    }

    /// Without an open photo a tray that works on that photo only (the look) cannot stay chosen: the home fach opens.
    pub(crate) fn drop_photo_only_tray(&mut self, has_photo: bool) {
        if !has_photo && self.left_tool.is_some_and(|t| tool_table::get(t).photo_only) { self.select_library(); }
    }

    pub(crate) fn select_library(&mut self) { self.left_tool = None; self.left_open = true; self.focus = Side::Right; }

    fn to_json(&self) -> Value {
        json!({"leftTools": self.left_tools.iter().map(|t| ui_memory::tool_key(*t)).collect::<Vec<_>>(),
               "rightOrder": self.right_tools.iter().map(|t| ui_memory::tool_key(*t)).collect::<Vec<_>>(),
               "leftTool": self.left_tool.map(ui_memory::tool_key), "rightTool": ui_memory::tool_key(self.right_tool), "leftOpen": self.left_open, "focus": self.focus.key()})
    }

    fn from_json(view: View, value: &Value) -> Self {
        let mut result = Self::default_for(view);
        if view.is_area() {
            // the global trays always stand on the left in their default order; only what is chosen is kept
            result.left_open = value.get("leftOpen").and_then(Value::as_bool).unwrap_or(true);
            result.left_tool = value.get("leftTool").and_then(Value::as_str).and_then(ui_memory::tool_from_key).filter(|t| result.side(*t) == Side::Left);
            result.focus = if value.get("focus").and_then(Value::as_str) == Some("left") && result.left_tool.is_some() { Side::Left } else { Side::Right };
            return result;
        }
        if let Some(items) = value.get("leftTools").and_then(Value::as_array) {
            result.left_tools.clear();
            for item in items {
                if let Some(tool) = item.as_str().and_then(ui_memory::tool_from_key) {
                    if tool_table::get(tool).allow_left && !result.left_tools.contains(&tool) { result.left_tools.push(tool); }
                }
            }
        }
        result.right_tools.clear();
        if let Some(items) = value.get("rightOrder").and_then(Value::as_array) {
            for item in items {
                if let Some(tool) = item.as_str().and_then(ui_memory::tool_from_key) {
                    if !result.left_tools.contains(&tool) && !result.right_tools.contains(&tool) && tool != ToolTab::Sensor { result.right_tools.push(tool); }
                }
            }
        }
        // task trays newer than the stored placement start on the left (where their defaults put them)
        for tool in NEW_LEFT_TASKS {
            let key = ui_memory::tool_key(tool);
            if value.get("leftTools").and_then(Value::as_array).is_some_and(|items| !items.iter().any(|v| v.as_str() == Some(key)))
                && !result.right_tools.contains(&tool) {
                // above the activity, which stays the last task
                let at = result.left_tools.iter().position(|t| *t == ToolTab::Activity).unwrap_or(result.left_tools.len());
                result.left_tools.insert(at, tool);
            }
        }
        // trays newer than the stored placement (the fach VERLAUF) join the left rail behind the look, like the global
        // trays do
        for tool in NEW_LEFT_TRAYS {
            let key = ui_memory::tool_key(tool);
            let stored = |name: &str| value.get(name).and_then(Value::as_array).is_some_and(|items| items.iter().any(|v| v.as_str() == Some(key)));
            if value.get("leftTools").is_some() && !stored("leftTools") && !stored("rightOrder") {
                let at = result.left_tools.iter().position(|t| *t == ToolTab::FilmLook).map_or(0, |p| p + 1);
                result.left_tools.insert(at, tool);
            }
        }
        let order_is_new = !result.left_tools.contains(&ToolTab::Order) && !result.right_tools.contains(&ToolTab::Order);
        for tool in tool_table::ALL {
            if tool != ToolTab::Sensor && !result.left_tools.contains(&tool) && !result.right_tools.contains(&tool) { result.right_tools.push(tool); }
        }
        result.sort_left();
        result.right_tools.sort_by_key(|t| if tool_table::get(*t).group == tool_table::Group::Tasks { 1 } else { 0 });
        // the fach ORDNEN, newer than the stored placement, stands behind Info like in the default arrangement
        if order_is_new {
            result.right_tools.retain(|t| *t != ToolTab::Order);
            let at = result.right_tools.iter().position(|t| *t == ToolTab::Info).map_or(0, |p| p + 1);
            result.right_tools.insert(at, ToolTab::Order);
        }
        result.right_tools.push(ToolTab::Sensor);
        result.left_open = value.get("leftOpen").and_then(Value::as_bool).unwrap_or(true);
        // a stored look chosen in the grid (before 1.9.4) is dropped: the library chooses the home tray again
        result.left_tool = value.get("leftTool").and_then(Value::as_str).and_then(ui_memory::tool_from_key).filter(|t| result.side(*t) == Side::Left && result.accepts(*t));
        result.right_tool = value.get("rightTool").and_then(Value::as_str).and_then(ui_memory::tool_from_key).filter(|t| result.side(*t) == Side::Right && result.accepts(*t)).unwrap_or_else(|| result.right_fallback());
        result.focus = if value.get("focus").and_then(Value::as_str) == Some("left") && result.left_tool.is_some() { Side::Left } else { Side::Right };
        result
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Placement { library: ViewPlacement, develop: ViewPlacement, darkroom: ViewPlacement, print: ViewPlacement, merge: ViewPlacement }

impl Default for Placement {
    fn default() -> Self { Self { library: ViewPlacement::default_for(View::Library), develop: ViewPlacement::default_for(View::Develop), darkroom: ViewPlacement::default_for(View::Darkroom), print: ViewPlacement::default_for(View::Print), merge: ViewPlacement::default_for(View::Merge) } }
}

impl Placement {
    pub(crate) fn view(&self, view: View) -> &ViewPlacement { match view { View::Library => &self.library, View::Develop => &self.develop, View::Darkroom => &self.darkroom, View::Print => &self.print, View::Merge => &self.merge } }
    pub(crate) fn view_mut(&mut self, view: View) -> &mut ViewPlacement { match view { View::Library => &mut self.library, View::Develop => &mut self.develop, View::Darkroom => &mut self.darkroom, View::Print => &mut self.print, View::Merge => &mut self.merge } }
    pub(crate) fn move_before(&mut self, view: View, tool: ToolTab, side: Side, before: Option<ToolTab>) -> bool {
        if view.is_area() || !self.view_mut(view).move_before(tool, side, before) { return false; }
        if tool_table::get(tool).global {
            let other = if view == View::Library { View::Develop } else { View::Library };
            let keep_selected = self.view(other).current() == tool;
            let left_open = self.view(other).left_open();
            self.view_mut(other).move_to(tool, side);
            if keep_selected {
                self.view_mut(other).select(tool);
                self.view_mut(other).set_left_open(left_open);
            }
        }
        true
    }
    pub(crate) fn move_to(&mut self, view: View, tool: ToolTab, side: Side) -> bool {
        self.move_before(view, tool, side, None)
    }
    pub(crate) fn reset(&mut self, view: View) {
        *self.view_mut(view) = ViewPlacement::default_for(view);
        for tool in tool_table::ALL.into_iter().filter(|t| tool_table::get(*t).global) {
            let side = self.view(view).side(tool);
            self.move_to(view, tool, side);
        }
    }
    pub(crate) fn reset_all(&mut self) { *self = Self::default(); }
    pub(crate) fn all_right(&mut self) {
        for view in [View::Library, View::Develop] {
            let state = self.view_mut(view);
            state.left_tools.clear();
            state.right_tools = tool_table::ALL.to_vec();
            state.left_tool = None;
            state.focus = Side::Right;
        }
    }
    pub(crate) fn to_json(&self) -> Value { json!({"v": 4, "library": self.library.to_json(), "develop": self.develop.to_json(), "darkroom": self.darkroom.to_json(), "print": self.print.to_json(), "merge": self.merge.to_json()}) }
    pub(crate) fn from_json(value: &Value, old_panels: &Value, old_interface: &Value) -> Self {
        if matches!(value.get("v").and_then(Value::as_u64), Some(1..=4)) {
            let mut result = Self { library: ViewPlacement::from_json(View::Library, &value["library"]), develop: ViewPlacement::from_json(View::Develop, &value["develop"]), darkroom: ViewPlacement::from_json(View::Darkroom, &value["darkroom"]), print: ViewPlacement::from_json(View::Print, &value["print"]), merge: ViewPlacement::from_json(View::Merge, &value["merge"]) };
            for tool in tool_table::ALL.into_iter().filter(|t| tool_table::get(*t).global) {
                let side = result.develop.side(tool);
                let selected = result.library.current() == tool;
                let left_open = result.library.left_open();
                result.library.move_to(tool, side);
                if selected { result.library.select(tool); result.library.set_left_open(left_open); }
            }
            return result;
        }
        let mut result = Self::default();
        let old = crate::panel_memory::merged((crate::panel_memory::LeftPanel::default(), true), old_panels).0;
        result.library.left_open = old.grid;
        if let Some(tool) = old_interface.get("tool").and_then(Value::as_str).and_then(ui_memory::tool_from_key) {
            if !matches!(tool, ToolTab::Crop | ToolTab::Sensor) { result.develop.select(tool); }
        }
        result.develop.left_open = old.photo;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_and_modal_tools() {
        let mut p = Placement::default();
        assert_eq!(p.view(View::Develop).side(ToolTab::FilmLook), Side::Left);
        assert_eq!(p.view(View::Library).side(ToolTab::FilmLook), Side::Left);
        for tool in TOOLS { if tool_table::get(tool).modal { assert!(!p.view_mut(View::Develop).move_to(tool, Side::Left)); } }
    }
    #[test]
    fn moving_and_fallback_keep_one_owner() {
        let mut p = Placement::default();
        let v = p.view_mut(View::Develop);
        v.select(ToolTab::FilmLook);
        assert!(v.move_to(ToolTab::FilmLook, Side::Right));
        assert_eq!(v.left_tool(), None);
        v.select(ToolTab::FilmLook);
        assert!(v.move_to(ToolTab::FilmLook, Side::Left));
        assert_ne!(v.right_tool(), ToolTab::FilmLook);
    }
    #[test]
    fn fallback_stays_on_the_right_after_moving_edit() {
        let mut p = Placement::default();
        let view = p.view_mut(View::Develop);
        assert!(view.move_to(ToolTab::Edit, Side::Left));
        assert_eq!(view.right_fallback(), ToolTab::Info);
        assert_ne!(view.sensor_anchor(), ToolTab::Info);
        assert_eq!(view.side(view.sensor_anchor()), Side::Right);
        assert_eq!(view.side(view.right_fallback()), Side::Right);
    }
    #[test]
    fn tool_order_survives_moves_and_json() {
        let mut p = Placement::default();
        assert!(p.move_before(View::Develop, ToolTab::Info, Side::Left, Some(ToolTab::FilmLook)));
        assert_eq!(p.view(View::Develop).tools(Side::Left), &[ToolTab::FilmLook, ToolTab::Info, ToolTab::History, ToolTab::Activity], "the left rail keeps the one order whatever the drop position");
        assert!(p.move_before(View::Develop, ToolTab::FilmLook, Side::Right, Some(ToolTab::Versions)));
        let right = p.view(View::Develop).tools(Side::Right);
        assert_eq!(right.iter().position(|t| *t == ToolTab::FilmLook).unwrap() + 1, right.iter().position(|t| *t == ToolTab::Versions).unwrap());
        assert_eq!(p, Placement::from_json(&p.to_json(), &Value::Null, &Value::Null));
    }
    #[test]
    fn left_order_is_the_same_in_every_view_and_after_loading_older_orders() {
        let p = Placement::default();
        for view in View::ALL { assert_eq!(p.view(view).tools(Side::Left), &[ToolTab::FilmLook, ToolTab::History, ToolTab::Activity], "{view:?}"); }
        // an older stored order (history before the look, as one view had it) is sorted when loaded
        let old = Placement::from_json(&json!({"v": 4, "library": {"leftTools": ["history", "filmLook", "activity"]}, "develop": {"leftTools": ["activity", "info", "history", "filmLook"]}}), &Value::Null, &Value::Null);
        assert_eq!(old.view(View::Library).tools(Side::Left), &[ToolTab::FilmLook, ToolTab::History, ToolTab::Activity]);
        assert_eq!(old.view(View::Develop).tools(Side::Left), &[ToolTab::FilmLook, ToolTab::Info, ToolTab::History, ToolTab::Activity]);
        // a tray dropped in front of the look lands in its place
        let mut p = Placement::default();
        assert!(p.move_before(View::Library, ToolTab::History, Side::Left, Some(ToolTab::FilmLook)));
        assert_eq!(p.view(View::Library).tools(Side::Left), &[ToolTab::FilmLook, ToolTab::History, ToolTab::Activity]);
    }

    #[test]
    fn json_roundtrip_and_reset() {
        let mut p = Placement::default();
        p.view_mut(View::Library).move_to(ToolTab::Info, Side::Left);
        p.view_mut(View::Library).select(ToolTab::Info);
        assert_eq!(p, Placement::from_json(&p.to_json(), &Value::Null, &Value::Null));
        p.reset(View::Library);
        assert_eq!(p, Placement::default());
        p.all_right();
        assert_eq!(p.view(View::Develop).side(ToolTab::FilmLook), Side::Right);
        assert_eq!(p.view(View::Library).side(ToolTab::Info), Side::Right);
        p.reset_all();
        assert_eq!(p, Placement::default());
    }
    #[test]
    fn photo_only_tray_is_dropped_without_a_photo() {
        let mut v = ViewPlacement::default_for(View::Print);
        v.select(ToolTab::FilmLook);
        v.drop_photo_only_tray(true);
        assert_eq!(v.left_tool(), Some(ToolTab::FilmLook));
        v.drop_photo_only_tray(false);
        assert_eq!(v.left_tool(), None);
        v.select(ToolTab::Activity);
        v.drop_photo_only_tray(false);
        assert_eq!(v.left_tool(), Some(ToolTab::Activity));
    }

    #[test]
    fn global_tools_move_together_and_tasks_stay_after_trays() {
        let mut p = Placement::default();
        assert!(p.move_to(View::Develop, ToolTab::Activity, Side::Right));
        assert_eq!(p.view(View::Library).side(ToolTab::Activity), Side::Right);
        assert!(p.move_before(View::Library, ToolTab::FilmLook, Side::Right, Some(ToolTab::Activity)));
        assert_eq!(p.view(View::Develop).side(ToolTab::FilmLook), Side::Right);
        for view in [View::Library, View::Develop] {
            let tools = p.view(view).tools(Side::Right);
            let task = tools.iter().position(|t| *t == ToolTab::Activity).unwrap();
            assert!(tools[..task].iter().all(|t| tool_table::get(*t).group == tool_table::Group::Trays));
            assert_eq!(tools.last(), Some(&ToolTab::Sensor));
        }
        assert_eq!(p, Placement::from_json(&p.to_json(), &Value::Null, &Value::Null));
    }

    #[test]
    fn reset_restores_global_tools_in_both_views() {
        let mut p = Placement::default();
        assert!(p.move_to(View::Develop, ToolTab::FilmLook, Side::Right));
        assert!(p.move_to(View::Library, ToolTab::Activity, Side::Right));
        p.reset(View::Library);
        for view in [View::Library, View::Develop] {
            assert_eq!(p.view(view).side(ToolTab::FilmLook), Side::Left);
            assert_eq!(p.view(view).side(ToolTab::Activity), Side::Left);
        }
    }

    #[test]
    fn version_one_migrates_activity_and_uses_develop_look_side() {
        let old = json!({"v": 1, "library": {"leftTools": [], "leftOpen": false}, "develop": {"leftTools": ["filmLook"], "leftOpen": true}});
        let p = Placement::from_json(&old, &Value::Null, &Value::Null);
        assert!(!p.view(View::Library).left_open());
        for view in [View::Library, View::Develop] {
            assert_eq!(p.view(view).side(ToolTab::FilmLook), Side::Left);
            assert_eq!(p.view(view).side(ToolTab::Activity), Side::Left);
        }
        assert_eq!(p.to_json()["v"], 4);
    }

    /// Version 4 (1.9.4): the fächer Import, Export and Presets are gone. A stored placement (v3) that still names them
    /// is read without them – on the left rail, in the right order, as the selected tool – and the left rail keeps
    /// Look, Verlauf and Activity; nothing else moves.
    #[test]
    fn version_three_with_import_export_presets_is_read_without_them() {
        let old = json!({"v": 3,
            "library": {"leftTools": ["filmLook", "history", "import", "export", "activity"], "rightOrder": ["info", "presets", "edit"], "leftTool": "export", "rightTool": "presets", "leftOpen": true, "focus": "left"},
            "develop": {"leftTools": ["filmLook", "import", "history", "activity"], "rightOrder": ["edit", "export", "presets", "versions"], "leftTool": "import", "rightTool": "edit", "leftOpen": false, "focus": "right"}});
        let p = Placement::from_json(&old, &Value::Null, &Value::Null);
        for view in [View::Library, View::Develop] {
            let v = p.view(view);
            assert!(v.tools(Side::Left).iter().all(|t| matches!(t, ToolTab::FilmLook | ToolTab::History | ToolTab::Activity)), "{view:?}");
            assert_eq!(v.tools(Side::Left).last(), Some(&ToolTab::Activity));
            assert_eq!(v.left_tool(), None, "the dropped fach is not the selected one any more");
        }
        let library = p.view(View::Library);
        assert_eq!(library.tools(Side::Right).first(), Some(&ToolTab::Info), "the order of what stays is kept");
        assert_eq!(library.right_tool(), library.right_fallback(), "a selected Presets falls back");
        assert_eq!(library.focus, Side::Right);
        assert!(!p.view(View::Develop).left_open());
        assert_eq!(p.to_json()["v"], 4);
        assert_eq!(p, Placement::from_json(&p.to_json(), &Value::Null, &Value::Null));
    }

    /// 1.9.4: the library grid never holds the look as the chosen fach (it would act on the active photo only, which
    /// reads like an action on the selection); Develop and the areas still do.
    #[test]
    fn the_library_never_holds_the_look() {
        let mut p = Placement::default();
        assert!(!p.view_mut(View::Library).select(ToolTab::FilmLook));
        assert_eq!(p.view(View::Library).left_tool(), None);
        assert_eq!(p.view(View::Library).current(), ToolTab::Info);
        assert!(p.view_mut(View::Develop).select(ToolTab::FilmLook));
        assert_eq!(p.view(View::Develop).left_tool(), Some(ToolTab::FilmLook));
        // the history stays selectable (its imports and exports belong to the library)
        assert!(p.view_mut(View::Library).select(ToolTab::History));
        // the look on the right side of the library: refused as well, the right tool stays
        assert!(p.move_to(View::Library, ToolTab::FilmLook, Side::Right));
        assert!(!p.view_mut(View::Library).select(ToolTab::FilmLook));
        assert_ne!(p.view(View::Library).right_tool(), ToolTab::FilmLook);
        // the global move keeps a selected look in Develop and does not hand it to the library
        let mut p = Placement::default();
        p.view_mut(View::Develop).select(ToolTab::FilmLook);
        assert!(p.move_before(View::Develop, ToolTab::FilmLook, Side::Right, None));
        assert!(p.view_mut(View::Develop).select(ToolTab::FilmLook));
        assert_eq!(p.view(View::Develop).right_tool(), ToolTab::FilmLook);
        assert_ne!(p.view(View::Library).right_tool(), ToolTab::FilmLook);
        assert_eq!(p.view(View::Library).left_tool(), None);
        // reset
        p.reset(View::Library);
        assert_eq!(p.view(View::Library).left_tool(), None);
        // stored values of an older version: a look chosen in the grid becomes the library, on either side
        for stored in [json!({"v": 4, "library": {"leftTools": ["filmLook", "history", "activity"], "leftTool": "filmLook", "focus": "left", "leftOpen": true}}),
                       json!({"v": 4, "library": {"leftTools": ["history", "activity"], "rightOrder": ["filmLook", "info", "edit"], "rightTool": "filmLook"}})] {
            let q = Placement::from_json(&stored, &Value::Null, &Value::Null);
            assert_eq!(q.view(View::Library).left_tool(), None);
            assert_ne!(q.view(View::Library).right_tool(), ToolTab::FilmLook);
            assert!(q.view(View::Library).left_open() || stored["library"].get("leftOpen").is_none());
            assert_eq!(q, Placement::from_json(&q.to_json(), &Value::Null, &Value::Null));
        }
    }

    #[test]
    fn areas_have_homes_of_their_own_and_borrow_nothing() {
        assert_eq!((View::Darkroom.left_home(), View::Darkroom.right_home()), (LeftHome::Darkroom, RightHome::Darkroom));
        assert_eq!((View::Print.left_home(), View::Print.right_home()), (LeftHome::Print, RightHome::Pages));
        assert_eq!((View::Develop.left_home(), View::Develop.right_home()), (LeftHome::Library, RightHome::Tools));
        assert!(View::ALL.iter().filter(|v| v.has_right_rail()).eq([View::Library, View::Develop].iter()));
        // the library is on every left rail; in the areas its click leaves the area
        assert!(View::ALL.iter().filter(|v| v.library_click_leaves_area()).eq([View::Darkroom, View::Print, View::Merge].iter()));
        let mut p = Placement::default();
        for view in [View::Darkroom, View::Print, View::Merge] {
            // only the global trays, all on the left, and none of the right-hand tools
            assert_eq!(p.view(view).tools(Side::Left), &[ToolTab::FilmLook, ToolTab::History, ToolTab::Activity]);
            assert!(p.view(view).tools(Side::Right).is_empty());
            assert_eq!(p.view(view).left_tool(), None, "the home tray is the fallback");
            assert!(!p.move_to(view, ToolTab::FilmLook, Side::Right));
            assert!(!p.move_to(view, ToolTab::Edit, Side::Left));
        }
        // a global tray moved to the right in Develop stays on the left of the areas
        assert!(p.move_to(View::Develop, ToolTab::Activity, Side::Right));
        assert_eq!(p.view(View::Library).side(ToolTab::Activity), Side::Right);
        assert_eq!(p.view(View::Darkroom).side(ToolTab::Activity), Side::Left);
        assert_eq!(p.view(View::Print).side(ToolTab::Activity), Side::Left);
        // all_right leaves the areas alone
        p.all_right();
        assert_eq!(p.view(View::Print).side(ToolTab::FilmLook), Side::Left);
    }

    #[test]
    fn areas_survive_json_and_older_versions_get_the_defaults() {
        let mut p = Placement::default();
        p.view_mut(View::Print).select(ToolTab::Activity);
        p.view_mut(View::Darkroom).set_left_open(false);
        let back = Placement::from_json(&p.to_json(), &Value::Null, &Value::Null);
        assert_eq!(back, p);
        assert_eq!(back.view(View::Print).left_tool(), Some(ToolTab::Activity));
        assert!(!back.view(View::Darkroom).left_open());
        let old = Placement::from_json(&json!({"v": 2, "library": {}, "develop": {"leftTools": ["filmLook"]}}), &Value::Null, &Value::Null);
        assert_eq!(old.view(View::Darkroom), Placement::default().view(View::Darkroom));
        assert_eq!(old.view(View::Print), Placement::default().view(View::Print));
        // a stored tray that is not global cannot be chosen in an area
        let odd = Placement::from_json(&json!({"v": 4, "print": {"leftTool": "edit"}}), &Value::Null, &Value::Null);
        assert_eq!(odd.view(View::Print).left_tool(), None);
    }

    #[test]
    fn old_settings_and_invalid_entries() {
        let p = Placement::from_json(&Value::Null, &json!({"left": {"grid": false, "photo": true}}), &json!({"tool": "filmLook"}));
        assert!(!p.view(View::Library).left_open());
        assert_eq!(p.view(View::Develop).left_tool(), Some(ToolTab::FilmLook));
        let closed = Placement::from_json(&Value::Null, &json!({"left": {"photo": false}}), &json!({"tool": "filmLook"}));
        assert!(!closed.view(View::Develop).left_open());
        let p = Placement::from_json(&json!({"v":1,"develop":{"leftTools":["crop","info","info","unknown"],"leftTool":"crop","rightTool":"info"}}), &Value::Null, &Value::Null);
        let v = p.view(View::Develop);
        assert_eq!(v.side(ToolTab::Crop), Side::Right);
        assert_eq!(v.left_tool(), None);
        assert_ne!(v.right_tool(), ToolTab::Info);
    }
}

impl crate::App {
    pub(crate) fn placement_view(&self) -> View {
        if self.in_grid() { View::Library } else { View::Develop }
    }

    /// The surface that is drawn now, areas included (`placement_view` is the one of the user-arranged rails and stays
    /// Library or Develop while the darkroom or Print is open).
    pub(crate) fn area_view(&self) -> View {
        if self.print_room.open { View::Print } else if self.merge_area_active() { View::Merge } else if self.darkroom_active() { View::Darkroom } else { self.placement_view() }
    }

    /// Keyboard-accessible menu alternative to dragging a movable tool.
    pub(crate) fn move_current_tool_to_other_side(&mut self) {
        if self.area_view().is_area() { return; }
        let view = self.placement_view();
        let tool = self.current_tool();
        let side = if self.placement.view(view).side(tool) == Side::Left { Side::Right } else { Side::Left };
        let panel = if side == Side::Left { crate::panel_width::Panel::Left } else { crate::panel_width::Panel::Right };
        if !self.request_panel_space(panel) { return; }
        if self.placement.move_to(view, tool, side) {
            self.placement.view_mut(view).select(tool);
            if side == Side::Right { self.set_right_open(true); }
        }
    }

    pub(crate) fn apply_tool_drop(&mut self) {
        let Some((key, side, before, drag_view)) = crate::sections::interact::take_tool_drop() else { return };
        let expected = if self.in_grid() { crate::panel_zones::View::Library } else { crate::panel_zones::View::Develop };
        if drag_view != Some(expected) || self.area_view().is_area() { return; }
        let Some(tool) = ui_memory::tool_from_key(&key) else { return };
        let before = before.as_deref().and_then(ui_memory::tool_from_key);
        let panel = if side == Side::Left { crate::panel_width::Panel::Left } else { crate::panel_width::Panel::Right };
        if !self.request_panel_space(panel) { return; }
        let view = self.placement_view();
        if self.placement.move_before(view, tool, side, before) {
            self.placement.view_mut(view).select(tool);
            if side == Side::Right { self.set_right_open(true); }
        }
    }

    pub(crate) fn editing_tool_open(&self) -> bool {
        let placement = self.placement.view(self.placement_view());
        ((self.show_right || self.peek[3]) && self.tool_rail_active().editing())
            || ((self.left_open() || self.peek[2]) && placement.left_tool().is_some_and(ToolTab::editing))
    }

    pub(crate) fn current_tool(&self) -> ToolTab {
        self.placement.view(self.placement_view()).current()
    }

    pub(crate) fn set_current_tool(&mut self, tool: ToolTab) {
        let view = self.placement_view();
        let state = self.placement.view_mut(view);
        let left_open = state.left_open();
        state.select(tool);
        state.set_left_open(left_open);
    }

    pub(crate) fn remember_tool_placement(&mut self, ctx: &eframe::egui::Context) {
        if (engine::env::var_os("GRAINEO_DATA_DIR").is_some() && engine::env::var_os("GRAINEO_TOOL_SIDES").is_some()) || self.placement_saved.as_ref() == Some(&self.placement) || self.placement_saved.is_none() || self.full_preview_on() || ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        crate::ui_memory::save(KEY, self.placement.to_json());
        self.placement_saved = Some(self.placement.clone());
    }
}

impl crate::App {
    /// A test-only placement for this process; never written to settings.
    pub(crate) fn test_tool_sides(&mut self) {
        if engine::env::var_os("GRAINEO_DATA_DIR").is_none() { return; }
        let Ok(spec) = engine::env::var("GRAINEO_TOOL_SIDES") else { return };
        let mut fields = spec.split(';');
        let view = match fields.next().unwrap_or("").trim().to_ascii_lowercase().as_str() {
            "library" => View::Library,
            "develop" => View::Develop,
            _ => return,
        };
        self.tab = if view == View::Library { crate::Tab::Library } else { crate::Tab::Develop };
        for field in fields {
            let Some((key, name)) = field.split_once('=') else { continue };
            let side = match key.trim() { "left" => Side::Left, "right" => Side::Right, _ => continue };
            if side == Side::Left && name.trim().eq_ignore_ascii_case("library") {
                self.placement.view_mut(view).select_library();
                continue;
            }
            let tool = crate::tool_table::ALL.into_iter().find(|t| ui_memory::tool_key(*t).eq_ignore_ascii_case(name.trim()));
            if let Some(tool) = tool {
                if self.placement.move_to(view, tool, side) {
                    let name = if view == View::Library { "library" } else { "develop" };
                    if self.placement.view_mut(view).select(tool) {
                        eprintln!("tool-side {name} {} {}", ui_memory::tool_key(tool), side.key());
                    } else {
                        eprintln!("tool-side refused {name} {}", ui_memory::tool_key(tool));
                    }
                }
            }
        }
        self.panels_changed_by_the_app();
    }
}
