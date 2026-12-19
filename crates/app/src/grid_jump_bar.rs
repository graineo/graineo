//! Jump bar of the library grid: when the grid is sorted by capture time, name, stars, aesthetic value or a text
//! field, has at least two groups ([`crate::grid_groups`]) and the option is on, it takes a lane of its own at the
//! right of the grid ([`LANE_W`], in place of the scroll bar; the grid is narrower by it and never covered). At rest the
//! lane shows faint strokes for the groups, longer ones for the major groups (year, initial letter, star count, band)
//! and the position; while scrolling or under the pointer the marks around the focus (pointer or position) are
//! magnified like an index strip: every group, brighter and longer, the major ones written. Only while the pointer is
//! on the lane (or drags) a card with the group's name stands upright left of it (it may cover photos). After 1.2 s of
//! rest it fades back. With many text groups ([`Grouping::coarse`]) only the major marks stand on the lane.
//!
//! The groups come from the sorted list of the grid ([`crate::grid_groups::Grouping`], one source for the lane and
//! the divider rows); their jump target is the top of the row of their first photo in the row table
//! ([`crate::grid_rows`]); strip position <-> scroll offset is linear over the content height.

use crate::grid_groups::{group_at, Group, Grouping};
use crate::grid_rows::RowTable;
use crate::lr;
use eframe::egui;
use sysdirs::clock::Instant;

/// Position on the strip (0 top … 1 bottom) of the middle of the view at scroll offset `offset`.
pub fn frac_of_offset(offset: f32, view_h: f32, content_h: f32) -> f32 {
    if content_h <= 0.0 {
        return 0.0;
    }
    ((offset + view_h / 2.0) / content_h).clamp(0.0, 1.0)
}

/// Scroll offset that puts strip position `frac` in the middle of the view (inverse of [`frac_of_offset`]).
pub fn offset_of_frac(frac: f32, view_h: f32, content_h: f32) -> f32 {
    (frac * content_h - view_h / 2.0).clamp(0.0, (content_h - view_h).max(0.0))
}

/// A mark on the strip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub group: usize,
    /// position on the strip, 0 … 1
    pub frac: f32,
    /// major group (first of a year, initial letter ...): long mark, never thinned out
    pub major: bool,
    /// room for a name (≥ [`LABEL_GAP`] to both neighbours)
    pub label: bool,
}

/// Least distance between two marks (pt); closer ones are left out (major marks never).
pub const MARK_GAP: f32 = 3.0;
/// Least distance for a month name.
pub const LABEL_GAP: f32 = 14.0;
/// At most this many marks.
pub const MAX_MARKS: usize = 300;

/// Marks of the groups on a strip `strip_h` high: each at the top of its first row, thinned out; `coarse`: only the
/// major groups.
pub fn marks(groups: &[Group], rows: &RowTable, content_h: f32, strip_h: f32, coarse: bool) -> Vec<Mark> {
    if content_h <= 0.0 || groups.is_empty() {
        return Vec::new();
    }
    let gap = MARK_GAP.max(strip_h / MAX_MARKS as f32);
    let mut out: Vec<Mark> = Vec::new();
    for (i, g) in groups.iter().enumerate() {
        if coarse && !g.major {
            continue;
        }
        let frac = (rows.top_of_pos(g.first).unwrap_or(0.0) / content_h).clamp(0.0, 1.0);
        if !g.major && out.last().is_some_and(|m| (frac - m.frac) * strip_h < gap) {
            continue;
        }
        out.push(Mark { group: i, frac, major: g.major, label: false });
    }
    for k in 0..out.len() {
        let before = k.checked_sub(1).map_or(f32::INFINITY, |j| (out[k].frac - out[j].frac) * strip_h);
        let after = out.get(k + 1).map_or(f32::INFINITY, |n| (n.frac - out[k].frac) * strip_h);
        out[k].label = before >= LABEL_GAP && after >= LABEL_GAP;
    }
    out
}

/// `v` limited to `lo..=hi`; with swapped bounds (a lane or window too small for its margins) the middle, never a
/// panic like `f32::clamp`.
fn clamp_in(v: f32, lo: f32, hi: f32) -> f32 {
    if lo > hi || lo.is_nan() || hi.is_nan() {
        (lo + hi) / 2.0
    } else {
        v.clamp(lo, hi)
    }
}

/// Grid narrower than this: short texts.
pub const NARROW: f32 = 420.0;
/// Width of the lane the jump bar takes at the right of the grid (the grid is narrower by it).
pub const LANE_W: f32 = 24.0;
/// Distance between the hairline of a group divider and the lane (pt).
pub const DIVIDER_GAP: f32 = 10.0;
/// Radius of the magnifier around the focus (pt).
const RADIUS: f32 = 90.0;
/// Least distance of marks far from the focus (close to it: [`MARK_GAP`]).
const FAR_GAP: f32 = 9.0;
/// Opacity of marks at rest and far from the focus.
const REST_ALPHA: f32 = 0.22;
/// Magnification above which the major marks are written.
const LABEL_LIFT: f32 = 0.2;
/// Rest before it fades back.
const REST_S: f32 = 1.2;
/// While the strip is dragged, previews are requested only after this rest (no flood of previews).
const PREVIEW_REST_MS: u128 = 150;

/// Test aid `GRAINEO_JUMPBAR_TEST="on;pointer=<f>;drag=<f0>:<f1>@<s>"` (alias `GRAINEO_TIMELINE_TEST`) (with `GRAINEO_DATA_DIR`): option on for this
/// run, pointer held over the strip at fraction f, a drag from f0 to f1 starting s seconds after the first show
/// (one second long, then held).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TestAid {
    pub on: bool,
    pub pointer: Option<f32>,
    pub drag: Option<(f32, f32, f32)>,
}

impl TestAid {
    pub fn parse(s: &str) -> TestAid {
        let mut t = TestAid::default();
        for part in s.split(';').map(str::trim) {
            if part == "on" {
                t.on = true;
            } else if let Some(v) = part.strip_prefix("pointer=") {
                t.pointer = v.parse().ok();
            } else if let Some(v) = part.strip_prefix("drag=") {
                let (span, at) = v.split_once('@').unwrap_or((v, "0"));
                if let (Some((a, b)), Ok(at)) = (span.split_once(':'), at.parse::<f32>()) {
                    if let (Ok(a), Ok(b)) = (a.parse(), b.parse()) {
                        t.drag = Some((a, b, at));
                    }
                }
            }
        }
        t
    }

    fn from_env() -> Option<TestAid> {
        engine::env::var_os("GRAINEO_DATA_DIR")?;
        engine::env::var("GRAINEO_JUMPBAR_TEST").or_else(|_| engine::env::var("GRAINEO_TIMELINE_TEST")).ok().map(|s| TestAid::parse(&s))
    }
}

/// State of the jump bar (one per library view).
pub struct JumpBar {
    /// the option (remembered with the view)
    pub on: bool,
    grouping: Grouping,
    /// list generation the groups were built for
    built_for: Option<u64>,
    last_offset: f32,
    last_active: Option<Instant>,
    dragging: bool,
    drag_moved: Option<Instant>,
    test: Option<TestAid>,
    test_start: Option<Instant>,
    /// left edge of the lane as last drawn (`None`: no lane), for the hairlines of the dividers
    lane_left: Option<f32>,
}

impl Default for JumpBar {
    fn default() -> Self {
        let test = TestAid::from_env();
        JumpBar { on: test.as_ref().is_some_and(|t| t.on), grouping: Grouping::default(), built_for: None, last_offset: 0.0, last_active: None, dragging: false, drag_moved: None, test, test_start: None, lane_left: None }
    }
}

/// What the grid hands to the strip each frame.
pub struct Frame<'a> {
    /// band of the scroll bar (screen coordinates)
    pub band: egui::Rect,
    pub rows: &'a RowTable,
    pub content_h: f32,
    pub view_h: f32,
    pub offset: f32,
    /// width of the grid (short texts below [`NARROW`])
    pub grid_w: f32,
}

impl JumpBar {
    /// Rebuild the groups when the list changed (`generation`); `build` gives the groups of the list as sorted.
    pub fn refresh(&mut self, generation: u64, build: impl FnOnce() -> Grouping) {
        if self.built_for != Some(generation) {
            self.grouping = build();
            self.built_for = Some(generation);
        }
    }

    /// Are the groups built for `generation`?
    pub fn is_built_for(&self, generation: u64) -> bool {
        self.built_for == Some(generation)
    }

    /// Where a divider's hairline ends: at `edge` without a lane, [`DIVIDER_GAP`] before the lane with one.
    pub fn divider_end(&self, edge: f32) -> f32 {
        self.lane_left.map_or(edge, |l| edge.min(l - DIVIDER_GAP))
    }

    /// No lane this frame (off, fits, not applying).
    pub fn hide_lane(&mut self) {
        self.lane_left = None;
    }

    /// Groups of the list of generation `generation` (`None`: not built for it).
    pub fn groups(&self, generation: u64) -> Option<&[Group]> {
        (self.built_for == Some(generation)).then_some(self.grouping.groups.as_slice())
    }

    /// Previews wait: the strip is being dragged and moved within the last 150 ms.
    pub fn previews_wait(&self) -> bool {
        self.dragging && self.drag_moved.is_some_and(|t| t.elapsed().as_millis() < PREVIEW_REST_MS)
    }

    /// Draws the strip and handles the pointer; returns a new scroll offset when it was clicked or dragged.
    pub fn show(&mut self, ui: &mut egui::Ui, f: Frame) -> Option<f32> {
        let now = Instant::now();
        let groups = self.grouping.groups.as_slice();
        let ctx = ui.ctx().clone();
        let id = egui::Id::unique("grid-timeline");
        let narrow = f.grid_w < NARROW;
        let band = f.band;
        self.lane_left = Some(band.left());
        let h = band.height().max(1.0);
        if (f.offset - self.last_offset).abs() > 0.5 {
            self.last_active = Some(now);
        }
        self.last_offset = f.offset;
        let started = *self.test_start.get_or_insert(now);
        let since = now.duration_since(started).as_secs_f32();
        let resp = ui.interact(band, id.with("field"), egui::Sense::click_and_drag());
        let mut pointer = resp.hover_pos().filter(|_| resp.hovered() || resp.dragged()).map(|p| p.y);
        let mut pressed = resp.is_pointer_button_down_on() || resp.dragged();
        if let Some(t) = &self.test {
            if let Some(fr) = t.pointer {
                pointer = Some(band.top() + fr * h);
            }
            if let Some((a, b, at)) = t.drag {
                if since >= at {
                    let k = ((since - at) / 1.0).clamp(0.0, 1.0);
                    pointer = Some(band.top() + (a + (b - a) * k) * h);
                    pressed = true;
                    if k < 1.0 {
                        ctx.request_repaint();
                    }
                } else {
                    ctx.request_repaint_after(std::time::Duration::from_secs_f32(at - since));
                }
            }
        }
        let mut target = None;
        if pressed {
            if let Some(y) = pointer {
                let frac = ((y - band.top()) / h).clamp(0.0, 1.0);
                let off = offset_of_frac(frac, f.view_h, f.content_h);
                if (off - f.offset).abs() > 0.5 {
                    target = Some(off);
                    self.drag_moved = Some(now);
                }
            }
            self.dragging = true;
            self.last_active = Some(now);
        } else {
            self.dragging = false;
        }
        if pointer.is_some() {
            self.last_active = Some(now);
        }
        let active = pointer.is_some() || pressed || self.last_active.is_some_and(|t| t.elapsed().as_secs_f32() < REST_S);
        let a = ctx.animate_bool_with_time(id, active, 0.2);
        if active {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        let pos_frac = frac_of_offset(f.offset, f.view_h, f.content_h);
        let mid_pos = f.rows.row_at(f.offset + f.view_h / 2.0);
        let mid_group = f.rows.photos(mid_pos).or_else(|| f.rows.photos(mid_pos + 1)).and_then(|(p, _)| group_at(groups, p)).or_else(|| (!groups.is_empty()).then(|| groups.len() - 1));
        resp.widget_info(|| egui::WidgetInfo::slider(true, pos_frac as f64, mid_group.and_then(|g| groups.get(g)).map(|g| g.key.text(false)).unwrap_or_default()));
        let painter = ui.painter().with_clip_rect(ctx.content_rect());
        // eased in on hover or scroll; at rest the marks stay as faint strokes
        let a = a * a * (3.0 - 2.0 * a);
        let edge = band.right() - 3.0;
        let py = band.top() + pos_frac * h;
        // focus of the magnifier: the pointer, else the position; the magnification grows in with `a`
        let focus = if pressed { py } else { pointer.unwrap_or(py) };
        let lift = |y: f32| -> f32 {
            let d = (y - focus) / RADIUS;
            a * (-d * d).exp()
        };
        // a hairline on the left edge parts the lane from the grid
        painter.line_segment([egui::pos2(band.left() + 0.5, band.top()), egui::pos2(band.left() + 0.5, band.bottom())], egui::Stroke::new(1.0, lr::RULE().gamma_multiply(0.5)));
        let marks = marks(groups, f.rows, f.content_h, h, self.grouping.coarse);
        // marks: sparse far from the focus, every group close to it (fisheye)
        let mut last_tick = f32::NEG_INFINITY;
        let mut last_label = f32::NEG_INFINITY;
        for m in &marks {
            let y = band.top() + m.frac * h;
            let k = lift(y);
            let gap = FAR_GAP + (MARK_GAP - FAR_GAP) * k;
            if !m.major && y - last_tick < gap {
                continue;
            }
            last_tick = y;
            let g = &groups[m.group];
            let base = if m.major { 0.45 } else { REST_ALPHA };
            let col = lr::TEXT_DIM().gamma_multiply(base + (1.0 - base) * k);
            let len = if m.major { 6.0 + 4.0 * k } else { 2.5 + 4.5 * k };
            painter.line_segment([egui::pos2(edge - len, y), egui::pos2(edge, y)], egui::Stroke::new(if m.major { 1.0 } else { 0.8 }, col));
            // major marks (two-digit year, initial letter, stars ...) inside the lane near the focus; names only in the bubble
            let ty = clamp_in(y, band.top() + 6.0, band.bottom() - 6.0);
            if m.major && k > LABEL_LIFT && ty - last_label >= 12.0 {
                let t = g.key.lane_text();
                painter.text(egui::pos2(edge - len - 2.0, ty), egui::Align2::RIGHT_CENTER, t, egui::FontId::proportional(8.5 + k), lr::TEXT().gamma_multiply(0.35 + 0.65 * k));
                last_label = ty;
            }
        }
        // position: a stroke across the lane (brighter while active)
        painter.line_segment([egui::pos2(band.left() + 3.0, py), egui::pos2(edge + 2.0, py)], egui::Stroke::new(1.5, lr::TEXT_STRONG().gamma_multiply(0.55 + 0.45 * a)));
        // bubble with the month left of the lane, only while the pointer is on it (or drags)
        let at = if pressed { Some(py) } else { pointer };
        if let Some(y) = at {
            let frac = ((y - band.top()) / h).clamp(0.0, 1.0);
            let probe = f.rows.row_at(frac * f.content_h);
            let probe = (0..=probe.min(f.rows.len().saturating_sub(1))).rev().find_map(|r| f.rows.photos(r).or_else(|| f.rows.header(r).and_then(|g| groups.get(g).map(|g| (g.first, 1)))));
            let gi = probe.and_then(|(p, _)| group_at(groups, p));
            if let Some(g) = gi.and_then(|g| groups.get(g)) {
                // a card left of the lane, upright, centred on the position stroke; it may cover photos
                let galley = painter.layout_no_wrap(g.key.text(narrow), egui::FontId::proportional(11.0), lr::TEXT());
                let size = galley.size() + egui::vec2(16.0, 10.0);
                let cy = clamp_in(y, band.top() + size.y / 2.0 + 2.0, band.bottom() - size.y / 2.0 - 2.0);
                let r = egui::Rect::from_min_size(egui::pos2(band.left() - 6.0 - size.x, cy - size.y / 2.0), size);
                painter.rect_filled(r.translate(egui::vec2(0.0, 1.0)).expand(1.0), 4.0, egui::Color32::BLACK.gamma_multiply(0.25 * a));
                painter.rect_filled(r, 4.0, lr::PANEL().gamma_multiply(0.98 * a));
                painter.rect_stroke(r, 4.0, egui::Stroke::new(1.0, lr::RULE().gamma_multiply(a)), egui::StrokeKind::Inside);
                painter.galley(egui::pos2(r.left() + 8.0, r.center().y - galley.size().y / 2.0), galley, lr::TEXT().gamma_multiply(a));
            }
        }
        target
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::grid_groups::{build_groups, GroupKey};

    fn m(s: &str) -> GroupKey {
        GroupKey::month_of(Some(s))
    }

    #[test]
    fn clamp_survives_tiny_lanes() {
        for h in [0.0_f32, 1.0, 11.0, 12.0, 40.0] {
            let (lo, hi) = (100.0 + 6.0, 100.0 + h - 6.0);
            let v = clamp_in(500.0, lo, hi);
            assert!(v.is_finite());
            if lo <= hi {
                assert!(v >= lo && v <= hi);
            }
        }
        assert_eq!(clamp_in(5.0, 0.0, 10.0), 5.0);
        assert_eq!(clamp_in(50.0, 0.0, 10.0), 10.0);
    }

    #[test]
    fn strip_position_round_trip() {
        let (view, content) = (800.0, 100_000.0);
        for off in [0.0f32, 1.0, 400.0, 50_000.0, 99_200.0] {
            let f = frac_of_offset(off, view, content);
            assert!((offset_of_frac(f, view, content) - off).abs() < 0.05, "{off}");
        }
        assert_eq!(offset_of_frac(0.0, view, content), 0.0);
        assert_eq!(offset_of_frac(1.0, view, content), content - view);
    }

    #[test]
    fn marks_by_photo_count_and_thinned() {
        // 5 years × 12 months, 10 photos each, 4 columns, 100 pt rows
        let mut months = Vec::new();
        for y in (2020..2025).rev() {
            for mo in (1..=12u8).rev() {
                months.extend(std::iter::repeat_n(GroupKey::Month(Some((y, mo))), 10));
            }
        }
        months.extend([GroupKey::Month(None), GroupKey::Month(None)]);
        let groups = build_groups(months.iter().cloned());
        let rows = RowTable::for_list(months.len(), None, 4, 100.0, 72.0);
        let content = rows.height(2.0);
        // tall strip: every month, years marked, month names where room
        let tall = marks(&groups, &rows, content, 3000.0, false);
        assert_eq!(tall.len(), groups.len());
        assert_eq!(tall.iter().filter(|m| m.major).count(), 5 + 1, "five years and the undated group");
        assert!(tall.iter().any(|m| m.label));
        // marks sit at the top of the first row of their group
        assert_eq!(tall[1].frac, rows.top_of_pos(groups[1].first).unwrap() / content);
        // short strip: thinned to ≥ 3 pt, years never
        let short = marks(&groups, &rows, content, 60.0, false);
        assert!(short.len() < groups.len());
        assert_eq!(short.iter().filter(|m| m.major).count(), 6);
        for w in short.windows(2) {
            assert!(w[1].major || (w[1].frac - w[0].frac) * 60.0 >= MARK_GAP - 1e-3);
        }
        assert!(marks(&[], &rows, content, 600.0, false).is_empty());
    }

    /// Oldest first the undated photos stand first (the order of the grid): their mark is long there too.
    #[test]
    fn undated_first_when_ascending() {
        let months = vec![GroupKey::Month(None), GroupKey::Month(None), m("2023-01-02"), m("2023-02-02"), m("2024-01-01")];
        let groups = build_groups(months.iter().cloned());
        assert_eq!(groups[0].key, GroupKey::Month(None));
        let rows = RowTable::for_list(months.len(), None, 1, 100.0, 72.0);
        let mk = marks(&groups, &rows, rows.height(2.0), 1000.0, false);
        assert!(mk[0].major && mk[1].major && !mk[2].major && mk[3].major, "{mk:?}");
    }

    #[test]
    fn test_aid_parses() {
        assert_eq!(TestAid::parse("on;pointer=0.4;drag=0.1:0.8@3"), TestAid { on: true, pointer: Some(0.4), drag: Some((0.1, 0.8, 3.0)) });
        assert_eq!(TestAid::parse(""), TestAid::default());
    }

    /// Many text groups: only the major marks (initial letters) stand on the lane.
    #[test]
    fn coarse_bar_marks_only_the_initials() {
        let keys: Vec<GroupKey> = (0..100).map(|i| crate::grid_groups::value_key(&format!("v{i:03}"), &format!("{}{i:03}", (b'A' + (i / 10) as u8) as char))).collect();
        let g = crate::grid_groups::grouping(keys);
        let rows = RowTable::for_list(100, None, 1, 100.0, 72.0);
        let content = rows.height(2.0);
        assert_eq!(marks(&g.groups, &rows, content, 3000.0, g.coarse).len(), 10);
        assert_eq!(marks(&g.groups, &rows, content, 3000.0, false).len(), 100);
    }

    /// Stars: six groups, all major, in the order of the list.
    #[test]
    fn stars_marks() {
        let keys = [5u8, 4, 3, 2, 1, 0].map(crate::grid_groups::star_key);
        let groups = build_groups(keys.iter().cloned());
        let rows = RowTable::for_list(6, None, 1, 100.0, 72.0);
        let mk = marks(&groups, &rows, rows.height(2.0), 1000.0, false);
        assert_eq!(mk.len(), 6);
        assert!(mk.iter().all(|m| m.major));
    }
}
