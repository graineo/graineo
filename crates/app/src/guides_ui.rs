//! "Lines" tool in Crop & Straighten: up to four guide lines (or one quadrilateral) drawn in the image determine the
//! perspective (see `develop::guides`). While a line is dragged the settings stay as they were (the image does not move
//! under the pointer); on release the new guides are committed as one step (⌘Z). An end point moves that end, the
//! line between them moves the whole line.
//!
//! At most two lines per direction (GitHub 30): a third vertical or horizontal line is never created – neither by
//! drawing nor by switching a line's direction –, a short hint says why. Each line has a name (V1, V2, H1, H2) shown
//! on the line and in the panel row that removes it.

use develop::geometry::Frame;
use develop::guides::{Guides, Line, Role, MAX_LINES};
use develop::upright::Segment;
use egui::Color32;

/// Grip radius of an end point or corner (screen points).
const GRIP: f32 = 9.0;
/// Distance from a line within which it is grabbed or clicked (screen points).
const LINE_GRIP: f32 = 6.0;
/// Snap distance with ⇧ (screen points).
const SNAP: f32 = 12.0;
/// Side of the loupe (points) and its magnification relative to the view.
const LOUPE: f32 = 128.0;
const LOUPE_ZOOM: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    /// New line from `a` (upright pixels) to the pointer
    New { a: [f32; 2] },
    /// End point `end` (0/1) of line `line`
    End { line: usize, end: usize },
    /// Corner of the quadrilateral
    Corner { i: usize },
    /// Whole line `line`, grabbed between its end points at `from` (upright pixels): moved, the angle stays
    Line { line: usize, from: [f32; 2] },
}

/// State of the tool (not saved).
pub struct GuidesUi {
    /// Guides when crop mode was opened (Esc restores them)
    pub saved: Option<Guides>,
    drag: Option<Drag>,
    /// Current position of the dragged point (upright pixels)
    at: [f32; 2],
    /// Show the whole rectified image with the area outside the photo (zoomed out)
    pub margins: bool,
    /// Crop after a change: the whole rectified image instead of the largest rectangle
    pub whole: bool,
    /// Detected edges for snapping (photo index); empty while the engine detects them (`Job::Edges`)
    segments: Option<(usize, Vec<Segment>)>,
    /// Short feedback below the list (text, time)
    pub msg: Option<(String, f64)>,
}

impl Default for GuidesUi {
    fn default() -> Self {
        Self { saved: None, drag: None, at: [0.0; 2], margins: true, whole: false, segments: None, msg: None }
    }
}

/// Mapping between the rectified image (where the crop lives) and the screen.
pub struct View<'a> {
    pub scr: &'a dyn Fn([f32; 2]) -> egui::Pos2,
    pub src: &'a dyn Fn(egui::Pos2) -> [f32; 2],
}

/// Default quadrilateral: a centred rectangle covering half the image.
pub fn default_quad() -> [[f32; 2]; 4] {
    [[0.25, 0.25], [0.75, 0.25], [0.75, 0.75], [0.25, 0.75]]
}

fn dist_seg(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> (f32, egui::Pos2) {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
    let q = a + ab * t;
    (q.distance(p), q)
}

/// Most lines of one direction: two verticals and two horizontals (four in all, `MAX_LINES`).
pub const PER_ROLE: usize = 2;
const _: () = assert!(2 * PER_ROLE == MAX_LINES);

/// Lines of `role` among `lines`, not counting line `except`.
fn count(lines: &[Line], role: Role, except: Option<usize>) -> usize {
    lines.iter().enumerate().filter(|(k, l)| l.role == role && Some(*k) != except).count()
}

/// May one more line of `role` be added (or line `except` take that direction)?
pub fn role_free(lines: &[Line], role: Role, except: Option<usize>) -> bool {
    count(lines, role, except) < PER_ROLE
}

/// Name of line `k`: its direction and its place among the lines of that direction ("V1", "V2", "H1", "H2").
pub fn line_name(lines: &[Line], k: usize) -> String {
    let role = lines[k].role;
    let n = lines[..k].iter().filter(|l| l.role == role).count() + 1;
    format!("{}{n}", if role == Role::Vertical { "V" } else { "H" })
}

/// The hint when a direction already has its two lines.
pub fn full_hint(role: Role) -> String {
    match role {
        Role::Vertical => crate::tr("Höchstens zwei senkrechte Linien").to_string(),
        Role::Horizontal => crate::tr("Höchstens zwei waagerechte Linien").to_string(),
    }
}

/// Line `k` with the other direction, or the hint why not (that direction has its two lines already).
pub fn toggled(guides: &Guides, k: usize) -> Result<Guides, String> {
    let to = guides.lines[k].role.toggled();
    if !role_free(&guides.lines, to, Some(k)) {
        return Err(full_hint(to));
    }
    let mut g = guides.clone();
    g.lines[k].role = to;
    Ok(g)
}

/// `guides` with the new line `l`, or the hint why not (four lines, or its direction has two).
pub fn with_line(guides: &Guides, l: Line) -> Result<Guides, String> {
    if guides.lines.len() >= MAX_LINES {
        return Err(crate::tr("4 Linien gesetzt").to_string());
    }
    if !role_free(&guides.lines, l.role, None) {
        return Err(full_hint(l.role));
    }
    let mut g = guides.clone();
    g.quad = None;
    g.lines.push(l);
    Ok(g)
}

fn line_color(role: Role) -> Color32 {
    match role {
        Role::Vertical => crate::lr::overlay(235),
        Role::Horizontal => crate::lr::BLUE(),
    }
}

impl GuidesUi {
    /// Margins view active for this frame? (only with the Lines tool and a guided correction)
    pub fn shows_margins(&self, frame: &Frame) -> bool {
        self.margins && frame.hom.is_some()
    }

    /// The view frame in crop mode: with margins shown, the bounding box of the whole rectified image.
    pub fn view_frame(&self, full: Frame) -> Frame {
        if !self.shows_margins(&full) {
            return full;
        }
        let q = full.valid_quad();
        let (ow, oh) = full.oriented();
        let (x0, x1) = q.iter().fold((0.0f32, ow), |(a, b), p| (a.min(p[0]), b.max(p[0])));
        let (y0, y1) = q.iter().fold((0.0f32, oh), |(a, b), p| (a.min(p[1]), b.max(p[1])));
        // bounded, so a degenerate correction can never zoom out without end
        let (x0, x1, y0, y1) = (x0.max(-ow), x1.min(2.0 * ow), y0.max(-oh), y1.min(2.0 * oh));
        Frame { cx: (x0 + x1) / 2.0, cy: (y0 + y1) / 2.0, w: x1 - x0, h: y1 - y0, ..full }
    }

    /// Grey area outside the photo inside the view (`frame`: current correction).
    pub fn paint_margins(&self, painter: &egui::Painter, view: &View, frame: &Frame, area: [egui::Pos2; 4]) {
        let q = frame.valid_quad().map(|p| (view.scr)(p));
        let fill = crate::lr::gray(0x20);
        let mut mesh = egui::Mesh::default();
        for i in 0..4 {
            let j = (i + 1) % 4;
            let base = mesh.vertices.len() as u32;
            for p in [area[i], area[j], q[j], q[i]] {
                mesh.colored_vertex(p, fill);
            }
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base, base + 2, base + 3);
        }
        painter.add(egui::Shape::mesh(mesh));
        painter.add(egui::Shape::closed_line(q.to_vec(), egui::Stroke::new(1.0, crate::lr::overlay(120))));
    }

    /// The end point or corner of the guides under the screen point `p`, if any.
    fn grip_hit(&self, view: &View, frame: &Frame, guides: &Guides, p: egui::Pos2) -> Option<Drag> {
        grip_hit(view, frame, guides, p)
    }

    /// Answer of `Job::Edges`: the edges of photo `index` to snap to (dropped when another photo was asked for since).
    pub fn edges_found(&mut self, index: usize, segments: Vec<Segment>) {
        if let Some((_, segs)) = self.segments.as_mut().filter(|(i, _)| *i == index) {
            *segs = segments;
        }
    }

    /// Is a guide being dragged right now?
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Draws the guides and handles the pointer. Returns new guides to commit (on release or a click on a line).
    /// `passive`: the pointer belongs to the crop frame this frame (a grip of it is hovered or dragged): only drawn.
    #[allow(clippy::too_many_arguments)]
    pub fn overlay(&mut self, ui: &egui::Ui, resp: &egui::Response, passive: bool, painter: &egui::Painter, rect: egui::Rect, view: &View, frame: &Frame, guides: &Guides, tex: egui::TextureId, full: [usize; 2], index: usize, ask_segments: impl FnOnce()) -> Option<Guides> {
        let (ow, oh) = frame.oriented();
        let to_px = |p: [f32; 2]| [p[0] * ow, p[1] * oh];
        let to_n = |p: [f32; 2]| [p[0] / ow, p[1] / oh];
        // upright pixels ↔ screen through the current correction
        let scr_u = |p: [f32; 2]| (view.scr)(frame.ori_to_view(p));
        let src_u = |q: egui::Pos2| frame.view_to_ori((view.src)(q));
        let shift = ui.input(|i| i.modifiers.shift);
        if shift && self.drag.is_some() && self.segments.as_ref().is_none_or(|(i, _)| *i != index) {
            self.segments = Some((index, Vec::new()));
            ask_segments();
        }
        let snap = |p: egui::Pos2, segs: &Option<(usize, Vec<Segment>)>| -> egui::Pos2 {
            let Some((_, segs)) = segs.as_ref().filter(|_| shift) else { return p };
            let mut best: Option<(f32, egui::Pos2)> = None;
            for s in segs {
                let (a, b) = (scr_u(s.p0), scr_u(s.p1));
                // an end point wins, otherwise the nearest point on the edge
                let cand = [(a.distance(p) * 0.7, a), (b.distance(p) * 0.7, b), dist_seg(p, a, b)];
                for (d, q) in cand {
                    if d < SNAP && best.is_none_or(|(bd, _)| d < bd) {
                        best = Some((d, q));
                    }
                }
            }
            best.map_or(p, |(_, q)| q)
        };
        let pointer = resp.interact_pointer_pos().or(resp.hover_pos()).filter(|_| !passive);

        // grips under the pointer
        let hit_grip = |p: egui::Pos2| self.grip_hit(view, frame, guides, p);
        let hit_line = |p: egui::Pos2| -> Option<usize> {
            if is_quad(guides) {
                return None;
            }
            guides.lines.iter().position(|l| dist_seg(p, scr_u(to_px(l.p0)), scr_u(to_px(l.p1))).0 < LINE_GRIP)
        };
        let hovered_grip = pointer.filter(|_| self.drag.is_none()).and_then(hit_grip);

        let mut out = None;
        let now = ui.input(|i| i.time);
        if passive {
            // the crop frame has the pointer: no new line, no role toggle
        } else if resp.drag_started() {
            let origin = ui.input(|i| i.pointer.press_origin()).or(pointer);
            if let Some(o) = origin {
                match hit_grip(o) {
                    Some(Drag::Line { line, .. }) => self.drag = Some(Drag::Line { line, from: src_u(o) }),
                    Some(d) => self.drag = Some(d),
                    None if is_quad(guides) => {}
                    None if guides.lines.len() >= MAX_LINES => {
                        self.msg = Some((crate::tr("4 Linien gesetzt").to_string(), now));
                    }
                    None => {
                        let a = src_u(snap(o, &self.segments));
                        self.drag = Some(Drag::New { a });
                    }
                }
                self.at = if matches!(self.drag, Some(Drag::Line { .. })) { src_u(o) } else { src_u(snap(o, &self.segments)) };
            }
        } else if resp.clicked() {
            if let Some(k) = pointer.and_then(hit_line) {
                match toggled(guides, k) {
                    Ok(g) => out = Some(g),
                    Err(hint) => self.msg = Some((hint, now)),
                }
            }
        }
        if let (Some(d), Some(p)) = (self.drag, pointer.filter(|_| resp.dragged() || resp.drag_stopped())) {
            // a moved line follows the pointer unsnapped (snapping is for points)
            self.at = if matches!(d, Drag::Line { .. }) { src_u(p) } else { src_u(snap(p, &self.segments)) };
        }

        // the guides as they would be with the drag applied (drawn), committed on release
        let mut shown = guides.clone();
        match self.drag {
            Some(Drag::End { line, end }) if line < shown.lines.len() => {
                let l = &mut shown.lines[line];
                if end == 0 { l.p0 = to_n(self.at) } else { l.p1 = to_n(self.at) }
            }
            Some(Drag::Corner { i }) => {
                if let Some(q) = shown.quad.as_mut() {
                    q[i] = to_n(self.at);
                }
            }
            Some(Drag::Line { line, from }) if line < shown.lines.len() => {
                let d = [self.at[0] - from[0], self.at[1] - from[1]];
                let l = &mut shown.lines[line];
                let shift = |p: [f32; 2]| {
                    let q = to_px(p);
                    to_n([q[0] + d[0], q[1] + d[1]])
                };
                (l.p0, l.p1) = (shift(l.p0), shift(l.p1));
            }
            _ => {}
        }
        let mut new_line = match self.drag {
            Some(Drag::New { a }) => {
                let b = self.at;
                ((b[0] - a[0]).hypot(b[1] - a[1]) > 0.02 * ow.max(oh)).then(|| Line { p0: to_n(a), p1: to_n(b), role: Role::by_angle(to_n(a), to_n(b), ow / oh) })
            }
            _ => None,
        };
        // its direction has two lines already: drawn grey without a name, refused on release
        let refused = new_line.is_some_and(|l| !role_free(&shown.lines, l.role, None));
        if let Some(l) = new_line.filter(|_| refused) {
            // say it while drawing, not only after the release
            self.msg = Some((full_hint(l.role), now));
        }

        // drawing
        let halo = egui::Stroke::new(3.5, Color32::from_black_alpha(130));
        let draw_line = |l: &Line, name: Option<String>, hot: bool| {
            let (a, b) = (scr_u(to_px(l.p0)), scr_u(to_px(l.p1)));
            let c = if name.is_some() { line_color(l.role) } else { crate::lr::overlay(120) };
            painter.line_segment([a, b], halo);
            painter.line_segment([a, b], egui::Stroke::new(if hot { 2.5 } else { 1.5 }, c));
            for p in [a, b] {
                painter.circle_filled(p, 5.0, Color32::from_black_alpha(150));
                painter.circle_stroke(p, 4.0, egui::Stroke::new(1.5, c));
            }
            // name in the middle (V1, V2, H1, H2), on a dark plate so it reads over light and dark parts
            let Some(t) = name else { return };
            let m = a.lerp(b, 0.5);
            // light text for both directions (blue on the dark plate read poorly); the plate's edge has the line's colour
            let g = painter.layout_no_wrap(t, egui::FontId::proportional(11.0), crate::lr::overlay(235));
            let r = egui::Rect::from_center_size(m + egui::vec2(12.0, 0.0), g.size() + egui::vec2(6.0, 2.0));
            painter.rect_filled(r, 0.0, Color32::from_black_alpha(170));
            painter.rect_stroke(r, 0.0, egui::Stroke::new(1.0, c), egui::StrokeKind::Inside);
            painter.galley(r.min + egui::vec2(3.0, 1.0), g, crate::lr::overlay(235));
        };
        if let Some(q) = shown.quad {
            let pts = q.map(|p| scr_u(to_px(p)));
            painter.add(egui::Shape::closed_line(pts.to_vec(), halo));
            painter.add(egui::Shape::closed_line(pts.to_vec(), egui::Stroke::new(1.5, crate::lr::BLUE())));
            for (i, p) in pts.iter().enumerate() {
                let hot = matches!(self.drag, Some(Drag::Corner { i: k }) if k == i) || hovered_grip == Some(Drag::Corner { i });
                painter.rect_filled(egui::Rect::from_center_size(*p, egui::vec2(11.0, 11.0)), 0.0, Color32::from_black_alpha(150));
                painter.rect_stroke(egui::Rect::from_center_size(*p, egui::vec2(if hot { 11.0 } else { 9.0 }, if hot { 11.0 } else { 9.0 })), 0.0, egui::Stroke::new(1.5, crate::lr::overlay(235)), egui::StrokeKind::Inside);
            }
        } else {
            let hover_line = pointer.filter(|_| self.drag.is_none()).and_then(hit_line);
            for (k, l) in shown.lines.iter().enumerate() {
                draw_line(l, Some(line_name(&shown.lines, k)), hover_line == Some(k) || matches!(self.drag, Some(Drag::End { line, .. } | Drag::Line { line, .. }) if line == k));
            }
            if let Some(l) = &new_line {
                let mut all = shown.lines.clone();
                all.push(*l);
                draw_line(l, (!refused).then(|| line_name(&all, all.len() - 1)), true);
            }
        }
        if passive {
            // the crop frame sets its own pointer (resize arrows)
        } else if matches!(self.drag.or(hovered_grip), Some(Drag::Line { .. })) {
            // the whole line is grabbed or under the pointer: it moves
            ui.ctx().set_cursor_icon(egui::CursorIcon::Move);
        } else if hovered_grip.is_some() || self.drag.is_some() || resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }

        // loupe in a fixed corner (away from the pointer) while a point is dragged
        if self.drag.is_some() {
            ui.ctx().request_repaint();
        }
        if self.drag.is_some_and(|d| !matches!(d, Drag::Line { .. })) {
            if let Some(p) = pointer {
                let left = p.x > rect.center().x;
                let corner = if left { rect.left_top() + egui::vec2(12.0, 12.0) } else { rect.right_top() + egui::vec2(-12.0 - LOUPE, 12.0) };
                self.paint_loupe(painter, egui::Rect::from_min_size(corner, egui::vec2(LOUPE, LOUPE)), view, frame, tex, full);
            }
            ui.ctx().request_repaint();
        }

        if resp.drag_stopped() {
            match self.drag.take() {
                Some(Drag::New { .. }) => {
                    if let Some(l) = new_line.take() {
                        match with_line(guides, l) {
                            Ok(g) => out = Some(g),
                            Err(hint) => self.msg = Some((hint, now)),
                        }
                    }
                }
                Some(Drag::End { .. } | Drag::Corner { .. }) => out = Some(shown),
                // a line only pressed and released in place is no step
                Some(Drag::Line { from, .. }) => out = (self.at != from).then_some(shown),
                None => {}
            }
        }
        out
    }

    /// Magnified view around the dragged point (rectified image, like the view).
    fn paint_loupe(&self, painter: &egui::Painter, r: egui::Rect, view: &View, frame: &Frame, tex: egui::TextureId, full: [usize; 2]) {
        let c = frame.ori_to_view(self.at);
        // screen points per rectified pixel in the view
        let k = (view.scr)([c[0] + 1.0, c[1]]).distance((view.scr)(c)).max(1e-4);
        let px_per_pt = 1.0 / (k * LOUPE_ZOOM);
        painter.rect_filled(r.expand(2.0), 0.0, Color32::from_black_alpha(200));
        let n = 12;
        let mut mesh = egui::Mesh::with_texture(tex);
        for j in 0..=n {
            for i in 0..=n {
                let (tx, ty) = (i as f32 / n as f32, j as f32 / n as f32);
                let d = egui::vec2((tx - 0.5) * r.width(), (ty - 0.5) * r.height());
                let q = [c[0] + d.x * px_per_pt, c[1] + d.y * px_per_pt];
                let s = frame.ori_to_src(frame.view_to_ori(q));
                mesh.vertices.push(egui::epaint::Vertex { pos: r.min + egui::vec2(tx * r.width(), ty * r.height()), uv: egui::pos2(s[0] / full[0] as f32, s[1] / full[1] as f32), color: Color32::WHITE });
            }
        }
        for j in 0..n {
            for i in 0..n {
                let a = (j * (n + 1) + i) as u32;
                let b = a + n as u32 + 1;
                mesh.add_triangle(a, a + 1, b + 1);
                mesh.add_triangle(a, b + 1, b);
            }
        }
        painter.with_clip_rect(r).add(egui::Shape::mesh(mesh));
        let m = r.center();
        let st = egui::Stroke::new(1.0, crate::lr::overlay(220));
        painter.line_segment([m - egui::vec2(10.0, 0.0), m + egui::vec2(10.0, 0.0)], st);
        painter.line_segment([m - egui::vec2(0.0, 10.0), m + egui::vec2(0.0, 10.0)], st);
        painter.rect_stroke(r, 0.0, egui::Stroke::new(1.0, crate::lr::overlay(160)), egui::StrokeKind::Outside);
    }
}

/// The kind of guides ("Art": Lines or Rectangle) is the photo's guides themselves: a quadrilateral means the
/// Rectangle kind. No separate UI flag, so the marked kind and the guides that act can never disagree (issue #28: after
/// "Linien löschen", Cancel or another photo a stale flag marked "Viereck" without a quadrilateral, nothing was drawn
/// and a click on "Viereck" did nothing).
pub fn is_quad(guides: &Guides) -> bool {
    guides.quad.is_some()
}

/// The end point or corner of the guides (lines, or the quadrilateral) under the screen point `p`.
fn grip_hit(view: &View, frame: &Frame, guides: &Guides, p: egui::Pos2) -> Option<Drag> {
    let (ow, oh) = frame.oriented();
    let scr = |n: [f32; 2]| (view.scr)(frame.ori_to_view([n[0] * ow, n[1] * oh]));
    if let Some(q) = guides.quad {
        return (0..4).find(|&i| scr(q[i]).distance(p) < GRIP).map(|i| Drag::Corner { i });
    }
    for (k, l) in guides.lines.iter().enumerate() {
        for (e, pt) in [l.p0, l.p1].iter().enumerate() {
            if scr(*pt).distance(p) < GRIP {
                return Some(Drag::End { line: k, end: e });
            }
        }
    }
    // end points win over the line between them (of any line)
    guides.lines.iter().position(|l| dist_seg(p, scr(l.p0), scr(l.p1)).0 < LINE_GRIP).map(|line| Drag::Line { line, from: [0.0; 2] })
}

/// Does a press at `p` take a guide (an end point, a corner or a line lies there)? Guides lie on top of the crop frame.
pub fn grip_at(view: &View, frame: &Frame, guides: &Guides, p: egui::Pos2) -> bool {
    grip_hit(view, frame, guides, p).is_some()
}

/// Test hook: `GRAINEO_GUIDES="v:x0,y0,x1,y1;h:…"` (normalised upright coordinates) or `"quad:x0,y0,…,x3,y3"`.
pub fn from_test_env(v: &str) -> Guides {
    let mut g = Guides::default();
    for part in v.split(';') {
        let (kind, nums) = part.split_once(':').unwrap_or(("", part));
        let n: Vec<f32> = nums.split(',').filter_map(|t| t.trim().parse().ok()).collect();
        match (kind.trim(), n.len()) {
            ("quad", 8) => g.quad = Some([[n[0], n[1]], [n[2], n[3]], [n[4], n[5]], [n[6], n[7]]]),
            ("v" | "h", 4) => {
                let l = Line { p0: [n[0], n[1]], p1: [n[2], n[3]], role: if kind.trim() == "v" { Role::Vertical } else { Role::Horizontal } };
                if g.lines.len() < MAX_LINES && role_free(&g.lines, l.role, None) {
                    g.lines.push(l);
                }
            }
            ("aspect", 1) => g.aspect = n[0],
            ("amount", 1) => g.amount = n[0],
            _ => {}
        }
    }
    g
}
