//! The one rule of the left rail: what a click on a point does, and which points carry a mark. Pure functions, no
//! `App`: drawing ([`rail_state`]) and clicking ([`rail_click`]) both read only this, so the table test below is the
//! whole specification and a change of the drawing cannot silently drop a mark (it did once: the area stroke vanished
//! while a global fach was open).
//!
//! Vocabulary. An *area* (Photos, Darkroom, Print, Merge) owns the middle and the right side; a *fach* owns only the left
//! side: the home fach of the area (Source / Darkroom / Print / Merge, `tool == None`) or a global fach (Look, History,
//! Activity). Exactly one left fach is shown, or none while the side is closed.
//!
//! Marks. Exactly one mark, never two: while the left side is open, the blue block behind
//! the active point (the point whose fach is open: the area's home fach, the Look or History); while it is closed, the
//! blue edge stroke at the point of the area that owns the middle.
//!
//! Click rules:
//! - Own area point: opens the home fach, or closes the side when the home fach is already open.
//! - Another area point: switches the middle. The darkroom, Print and Merge open their home fach; Photos opens again the fach
//!   the surface of Photos (grid or single image) had last, so a Look or History chosen there is still there (the left
//!   fach is remembered per surface, never reset to the library by the way back).
//! - Look: a fach of the open photo, never of an area. From the darkroom or Print it leads back to the single image of
//!   Photos with the Look open (right side: Edit), so a chosen look is seen on the photo. In the grid the point is
//!   greyed and does nothing.
//! - Any other fach: opens in the area as it is; a click on the open one closes the side.

use crate::{area_nav::Area, workspace::ToolTab};

/// What the rail knows: the area, the shape of Photos, and the left side of the surface drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RailState {
    pub area: Area,
    /// Photos shows (or, while another area has the middle, will show again) the single image; `false` = the grid
    pub single: bool,
    /// the global fach chosen on the left, `None` = the home fach of the area
    pub tool: Option<ToolTab>,
    /// the left side is open
    pub open: bool,
}

/// A point of the rail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Point {
    Area(Area),
    Tool(ToolTab),
}

/// How a point is marked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    /// blue surface: this fach is open
    Block,
    /// edge stroke: this point is the area / the chosen fach, but its fach is not the one open
    Stroke,
}

impl Mark {
    pub(crate) fn name(self) -> &'static str { match self { Mark::Block => "block", Mark::Stroke => "stroke" } }
}

/// The marks of the rail for a state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RailMarks {
    /// the area point: the block while its home fach is open, the stroke while the side is closed
    pub area: Option<(Area, Mark)>,
    /// the point of the open global fach (block); none while the side is closed
    pub tool: Option<ToolTab>,
}

impl RailMarks {
    pub(crate) fn of_area(&self, area: Area) -> Option<Mark> { self.area.filter(|(a, _)| *a == area).map(|(_, m)| m) }
    pub(crate) fn of_tool(&self, tool: ToolTab) -> Option<Mark> { (self.tool == Some(tool)).then_some(Mark::Block) }
}

/// What the rail draws for `s`.
pub(crate) fn rail_state(s: RailState) -> RailMarks {
    match (s.open, s.tool) {
        (true, None) => RailMarks { area: Some((s.area, Mark::Block)), tool: None },
        (true, Some(t)) => RailMarks { area: None, tool: Some(t) },
        (false, _) => RailMarks { area: Some((s.area, Mark::Stroke)), tool: None },
    }
}

/// The state after a click on `point`. `photos_tool(single)` is the global fach the surface of Photos (grid or single
/// image) had chosen last. Unchanged state = the click does nothing.
pub(crate) fn rail_click(s: RailState, photos_tool: &dyn Fn(bool) -> Option<ToolTab>, point: Point) -> RailState {
    match point {
        Point::Area(a) if a == s.area => {
            if s.open && s.tool.is_none() { RailState { open: false, ..s } } else { RailState { tool: None, open: true, ..s } }
        }
        Point::Area(a) => RailState { area: a, tool: if a == Area::Photos { photos_tool(s.single) } else { None }, open: true, ..s },
        Point::Tool(ToolTab::FilmLook) if s.area != Area::Photos => RailState { area: Area::Photos, single: true, tool: Some(ToolTab::FilmLook), open: true },
        Point::Tool(ToolTab::FilmLook) if !s.single => s,
        Point::Tool(t) => {
            if s.open && s.tool == Some(t) { RailState { open: false, ..s } } else { RailState { tool: Some(t), open: true, ..s } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Area::{Darkroom, Merge, Photos, Print};
    use ToolTab::{FilmLook as Look, History};

    fn st(area: Area, single: bool, tool: Option<ToolTab>, open: bool) -> RailState { RailState { area, single, tool, open } }

    /// What Photos had chosen last, in the table below: the grid History, the single image Look.
    fn memory(single: bool) -> Option<ToolTab> { if single { Some(Look) } else { Some(History) } }

    /// Every start state the app can reach: area x shape x left fach x side open.
    fn starts() -> Vec<RailState> {
        let mut v = Vec::new();
        for (area, single) in [(Photos, false), (Photos, true), (Darkroom, true), (Print, true), (Print, false), (Merge, true), (Merge, false)] {
            for tool in [None, Some(History), Some(Look)] {
                // the look is a fach of the single image only
                if tool == Some(Look) && (area != Photos || !single) { continue; }
                for open in [true, false] { v.push(st(area, single, tool, open)); }
            }
        }
        v
    }

    #[test]
    fn exactly_one_mark_block_behind_the_open_fach_or_stroke_at_the_area() {
        for s in starts() {
            let m = rail_state(s);
            let marks = m.area.is_some() as u8 + m.tool.is_some() as u8;
            assert_eq!(marks, 1, "{s:?}");
            if s.open {
                match s.tool {
                    None => assert_eq!(m.of_area(s.area), Some(Mark::Block), "{s:?}"),
                    Some(t) => { assert_eq!(m.of_tool(t), Some(Mark::Block), "{s:?}"); assert_eq!(m.area, None, "{s:?}"); }
                }
            } else {
                assert_eq!((m.area, m.tool), (Some((s.area, Mark::Stroke)), None), "{s:?}");
            }
        }
    }

    /// The matrix, written out for the cases that matter.
    #[test]
    fn transition_table() {
        let table = [
            // own area point: home fach opens, or the side closes
            (st(Photos, false, None, true), Point::Area(Photos), st(Photos, false, None, false)),
            (st(Photos, false, None, false), Point::Area(Photos), st(Photos, false, None, true)),
            (st(Photos, true, Some(History), true), Point::Area(Photos), st(Photos, true, None, true)),
            (st(Darkroom, true, None, true), Point::Area(Darkroom), st(Darkroom, true, None, false)),
            (st(Darkroom, true, Some(History), true), Point::Area(Darkroom), st(Darkroom, true, None, true)),
            (st(Print, true, None, false), Point::Area(Print), st(Print, true, None, true)),
            // another area: darkroom/print home, Photos the fach it had
            (st(Photos, true, Some(Look), true), Point::Area(Darkroom), st(Darkroom, true, None, true)),
            (st(Photos, false, None, false), Point::Area(Print), st(Print, false, None, true)),
            (st(Darkroom, true, Some(History), true), Point::Area(Photos), st(Photos, true, Some(Look), true)),
            (st(Print, false, Some(History), true), Point::Area(Photos), st(Photos, false, Some(History), true)),
            (st(Print, true, None, true), Point::Area(Darkroom), st(Darkroom, true, None, true)),
            (st(Darkroom, true, None, true), Point::Area(Print), st(Print, true, None, true)),
            (st(Photos, false, None, false), Point::Area(Merge), st(Merge, false, None, true)),
            (st(Merge, false, Some(History), true), Point::Area(Photos), st(Photos, false, Some(History), true)),
            (st(Merge, true, None, true), Point::Area(Merge), st(Merge, true, None, false)),
            // the look always leads back to the single image
            (st(Darkroom, true, None, true), Point::Tool(Look), st(Photos, true, Some(Look), true)),
            (st(Darkroom, true, Some(History), false), Point::Tool(Look), st(Photos, true, Some(Look), true)),
            (st(Print, false, None, true), Point::Tool(Look), st(Photos, true, Some(Look), true)),
            (st(Photos, true, None, true), Point::Tool(Look), st(Photos, true, Some(Look), true)),
            (st(Photos, true, Some(Look), true), Point::Tool(Look), st(Photos, true, Some(Look), false)),
            (st(Photos, true, Some(Look), false), Point::Tool(Look), st(Photos, true, Some(Look), true)),
            (st(Photos, false, None, true), Point::Tool(Look), st(Photos, false, None, true)),
            // other fächer stay in the area
            (st(Darkroom, true, None, true), Point::Tool(History), st(Darkroom, true, Some(History), true)),
            (st(Print, true, None, true), Point::Tool(History), st(Print, true, Some(History), true)),
            (st(Photos, false, None, true), Point::Tool(History), st(Photos, false, Some(History), true)),
            (st(Darkroom, true, Some(History), true), Point::Tool(History), st(Darkroom, true, Some(History), false)),
            (st(Print, true, Some(History), false), Point::Tool(History), st(Print, true, Some(History), true)),
        ];
        for (from, point, to) in table {
            assert_eq!(rail_click(from, &memory, point), to, "{from:?} + {point:?}");
        }
    }

    #[test]
    fn rules_hold_for_every_start_and_point() {
        let points = [Point::Area(Photos), Point::Area(Darkroom), Point::Area(Print), Point::Area(Merge), Point::Tool(Look), Point::Tool(History)];
        for s in starts() {
            for p in points {
                let to = rail_click(s, &memory, p);
                match p {
                    Point::Area(a) if a != s.area => { assert!(to.open && to.area == a, "{s:?} {p:?}"); }
                    Point::Tool(Look) if s.area != Photos => { assert_eq!((to.area, to.single, to.tool, to.open), (Photos, true, Some(Look), true), "{s:?} {p:?}"); }
                    _ => { assert_eq!(to.area, s.area, "{s:?} {p:?}"); }
                }
                // the darkroom and Print are entered on their home fach
                if let Point::Area(a @ (Darkroom | Print | Merge)) = p { if a != s.area { assert_eq!(to.tool, None, "{s:?} {p:?}"); } }
                // the result carries exactly one mark
                let m = rail_state(to);
                assert_eq!(m.area.is_some() as u8 + m.tool.is_some() as u8, 1);
            }
        }
    }
}
