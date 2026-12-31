//! Corrections of a stack in the merge area (`merge_area.rs`): one brush and the bracket on the ruler. The bracket says
//! where a place comes from: a range of frames is stacked again there, a single frame is painted in. The two buttons
//! (and keys) only choose how the bracket begins – around the depth under the stroke, or on the frame of the ruler;
//! dragging its handles turns one into the other. The strokes are those of the local masks (`masks_ui.rs`); what they
//! say is stored in the recipe (`focus::Settings::corrections`) and computed by `focus::corrections`.

use eframe::egui;
use egui::Rect;
use focus::Correction;
use masks::Mask;

use crate::merge_area::{Look, Stack};
use crate::merge_within::Of;
use crate::{focus_panel, lr, mask_parts, masks_ui, App};

/// How the bracket of a new correction begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tool {
    /// around the depth under the stroke
    Restack,
    /// on the current frame
    Paint,
}

/// A stroke being drawn.
struct Stroke {
    /// the correction it goes into (`None`: a new one)
    target: Option<usize>,
    mask: Mask,
    /// index of the part of the mask it is drawn into, and whether it erases
    part: usize,
    erases: bool,
}

pub(crate) struct State {
    pub tool: Option<Tool>,
    /// the correction chosen in the list
    pub selected: Option<usize>,
    /// size, hardness, flow, density, as the masks have them
    brush: [f32; 4],
    stroke: Option<Stroke>,
    /// the bracket set by hand for the next strokes of [`Tool::Restack`]
    range: Option<(usize, usize)>,
    /// the bracket while its handle is held
    held: Option<(usize, usize)>,
    /// correction under the pointer in the list
    hovered: Option<usize>,
    /// place the pointer was on last while the tool is on (fractions of the result)
    pointer: Option<[f32; 2]>,
    veil: Option<(u64, egui::TextureHandle)>,
    pub within: crate::merge_within::State,
}

impl Default for State {
    fn default() -> Self {
        State { tool: None, selected: None, brush: [masks_ui::BRUSH[0], masks_ui::BRUSH[1], 1.0, 1.0], stroke: None, range: None, held: None, hovered: None, pointer: None, veil: None, within: Default::default() }
    }
}

impl State {
    /// The brush takes the pointer over the photo.
    pub fn painting(&self) -> bool {
        self.tool.is_some()
    }

    /// No tool, nothing chosen.
    pub fn put_down(&mut self) {
        (self.tool, self.selected, self.stroke, self.range, self.held) = (None, None, None, None, None);
    }
}

/// How many frames lie beside the depths of a place on either side of its bracket.
const BESIDE: usize = 1;

/// The bracket around `depths` (frames of the places, any order) in a stack of `n`: of the middle half, so that what the
/// stroke only touches does not count, a frame more on either side.
fn around(mut depths: Vec<usize>, n: usize) -> Option<(usize, usize)> {
    depths.sort_unstable();
    let last = depths.len().checked_sub(1)?;
    let at = |share: usize| depths[last * share / 100];
    let (a, b) = (at(25).saturating_sub(BESIDE), (at(75) + BESIDE).min(n.checked_sub(1)?));
    Some((a, b))
}

/// The bracket of a handle dragged to `to`: the other end stays, the two never cross.
pub(crate) fn dragged((a, b): (usize, usize), end: bool, to: usize) -> (usize, usize) {
    if end { (a, to.max(a)) } else { (to.min(b), b) }
}

/// `strokes` erased completely or never drawn: nothing to store.
fn empty(mask: &Mask) -> bool {
    mask_parts::split(mask).parts.iter().all(|(_, m)| mask_parts::strokes(m) == 0)
}

fn range_text((a, b): (usize, usize)) -> String {
    if a == b { (a + 1).to_string() } else { format!("{}–{}", a + 1, b + 1) }
}

/// Where the strokes count: the whole picture of the reference and the part of it the result shows.
#[derive(Clone, Copy)]
pub(crate) struct Lay {
    whole: [f32; 4],
    area: [f32; 4],
}

impl Lay {
    pub fn of(r: &focus::Report) -> Option<Lay> {
        (r.whole[2] > 0 && r.area[2] > 0).then(|| Lay { whole: r.whole.map(|v| v as f32), area: r.area.map(|v| v as f32) })
    }

    /// Fractions of the result → fractions of the whole picture.
    pub fn to_whole(self, uv: [f32; 2]) -> [f32; 2] {
        std::array::from_fn(|i| (self.area[i] + uv[i] * self.area[i + 2] - self.whole[i]) / self.whole[i + 2])
    }

    pub fn to_area(self, uv: [f32; 2]) -> [f32; 2] {
        std::array::from_fn(|i| (self.whole[i] + uv[i] * self.whole[i + 2] - self.area[i]) / self.area[i + 2])
    }

    pub fn short(self) -> f32 {
        self.whole[2].min(self.whole[3])
    }

    /// Size of the whole picture.
    pub fn size(self) -> [f32; 2] {
        [self.whole[2], self.whole[3]]
    }

    /// Width of the part the result shows.
    pub fn shown(self) -> f32 {
        self.area[2]
    }
}

/// The photo in the viewer as the brush needs it.
pub(crate) struct Photo<'a> {
    pub ui: &'a egui::Ui,
    pub resp: &'a egui::Response,
    pub painter: &'a egui::Painter,
    pub rect: Rect,
    pub frame: &'a crate::Frame,
    /// size of the result
    pub full: [f32; 2],
    pub avail: Rect,
}

impl Photo<'_> {
    /// Place on the result (fractions), not beyond its edge.
    fn uv(&self, pos: egui::Pos2) -> [f32; 2] {
        let u = (pos - self.rect.min) / self.rect.size();
        let q = self.frame.to_src([u.x, u.y]);
        [(q[0] / self.full[0]).clamp(0.0, 1.0), (q[1] / self.full[1]).clamp(0.0, 1.0)]
    }

    pub fn on_screen(&self, uv: [f32; 2]) -> egui::Pos2 {
        let u = self.frame.from_src([uv[0] * self.full[0], uv[1] * self.full[1]]);
        self.rect.min + egui::vec2(u[0], u[1]) * self.rect.size()
    }

    fn holds(&self, p: egui::Pos2) -> bool {
        self.rect.contains(p) && self.avail.contains(p)
    }
}

impl App {
    /// A tool on or off (its button, its key).
    pub(crate) fn merge_correct(&mut self, tool: Tool) {
        let Some(s) = self.merge_stack().filter(|s| !s.open && !s.locked()) else { return };
        let m = &mut self.merge_area;
        let c = &mut m.corrections;
        (c.stroke, c.range, c.pointer) = (None, None, None);
        if c.tool == Some(tool) {
            c.tool = None;
            return;
        }
        c.tool = Some(tool);
        m.look = Look::Result;
        // the chosen correction goes on only with its own kind
        let single = c.selected.and_then(|i| s.settings.corrections.get(i)).map(|c| c.single().is_some());
        if single != Some(tool == Tool::Paint) {
            c.selected = None;
        }
    }

    /// Choose correction `i` (again: none).
    fn merge_correction_choose(&mut self, s: &Stack, i: usize) {
        let m = &mut self.merge_area;
        let c = &mut m.corrections;
        c.range = None;
        if c.selected == Some(i) {
            c.selected = None;
            return;
        }
        let Some(chosen) = s.settings.corrections.get(i) else { return };
        c.selected = Some(i);
        m.look = Look::Result;
        if let Some(k) = chosen.single() {
            (m.at, m.follow) = (k.min(s.n() - 1), true);
        }
        if c.tool.is_some() {
            c.tool = Some(if chosen.single().is_some() { Tool::Paint } else { Tool::Restack });
        }
    }

    pub(crate) fn merge_corrections_change(&mut self, s: &Stack, change: impl FnOnce(&mut Vec<Correction>)) {
        let mut settings = s.settings.clone();
        change(&mut settings.corrections);
        self.merge_area_change(settings);
    }

    /// The chosen correction is limited to something else.
    fn merge_correction_limit(&mut self, s: &Stack, limit: Option<Option<focus::corrections::Within>>) {
        let chosen = self.merge_area.corrections.selected.filter(|i| *i < s.settings.corrections.len());
        if let Some((limit, i)) = limit.zip(chosen) {
            self.merge_corrections_change(s, |c| c[i].within = limit);
        }
    }

    pub(crate) fn merge_correction_remove(&mut self, i: usize) {
        let Some(s) = self.merge_stack().filter(|s| i < s.settings.corrections.len()) else { return };
        self.merge_corrections_change(&s, |c| drop(c.remove(i)));
        let c = &mut self.merge_area.corrections;
        c.selected = c.selected.filter(|k| *k != i).map(|k| if k > i { k - 1 } else { k });
        c.hovered = None;
    }

    /// The bracket on the ruler: of the correction chosen, else of the next stroke; `None`: there is none.
    pub(crate) fn merge_bracket(&self, s: &Stack) -> Option<(usize, usize)> {
        let m = &self.merge_area;
        let c = &m.corrections;
        if s.open {
            return None;
        }
        if c.held.is_some() {
            return c.held;
        }
        if let Some(chosen) = c.selected.and_then(|i| s.settings.corrections.get(i)) {
            return Some((chosen.from, chosen.to));
        }
        match c.tool? {
            Tool::Paint => Some((m.at, m.at)),
            Tool::Restack => {
                let under = |uv: [f32; 2]| self.depths_around(s, |p| (p[0] - uv[0]).hypot(p[1] - uv[1]) < c.brush[0]);
                Some(c.range.or_else(|| under(c.pointer?)).unwrap_or((0, s.n() - 1)))
            }
        }
    }

    /// The bracket around the depths of the places (fractions of the result) that `lies` names.
    fn depths_around(&self, s: &Stack, lies: impl Fn([f32; 2]) -> bool) -> Option<(usize, usize)> {
        let last = s.n().max(2) - 1;
        focus_panel::with_depth(&s.info.key, |px, w, h| {
            let at = |i: usize| [(i % w) as f32 / w as f32, (i / w) as f32 / h as f32];
            let depths = px.iter().enumerate().filter(|(i, _)| lies(at(*i))).map(|(_, p)| (p[0].clamp(0.0, 1.0) * last as f32).round() as usize).collect();
            around(depths, s.n())
        })?
    }

    /// A handle of the bracket was moved; `done`: let go.
    pub(crate) fn merge_bracket_moved(&mut self, s: &Stack, range: (usize, usize), done: bool) {
        let m = &mut self.merge_area;
        let c = &mut m.corrections;
        if !done {
            c.held = Some(range);
            return;
        }
        c.held = None;
        if c.tool.is_some() {
            c.tool = Some(if range.0 == range.1 { Tool::Paint } else { Tool::Restack });
        }
        match c.selected.filter(|i| *i < s.settings.corrections.len()) {
            Some(i) => self.merge_corrections_change(s, |c| (c[i].from, c[i].to) = range),
            None if range.0 == range.1 => (m.at, m.follow, c.range) = (range.0, true, None),
            None => c.range = Some(range),
        }
    }

    /// The current frame changed while painting: the next stroke takes that one.
    pub(crate) fn merge_correction_frame(&mut self) {
        let c = &mut self.merge_area.corrections;
        if c.tool == Some(Tool::Paint) {
            c.selected = None;
        }
    }

    /// One layer of Esc; `None`: nothing of the corrections is open.
    pub(crate) fn merge_corrections_escape(&mut self) -> Option<&'static str> {
        let c = &mut self.merge_area.corrections;
        if c.stroke.take().is_some() {
            return Some("merge area: stroke");
        }
        if c.tool.take().is_some() {
            (c.range, c.held) = (None, None);
            return Some("merge area: brush");
        }
        c.selected.take().map(|_| "merge area: correction")
    }

    /// Brush, ring and veil over the photo.
    pub(crate) fn merge_corrections_photo(&mut self, p: &Photo, s: &Stack) {
        if self.merge_area.look != Look::Result {
            (self.merge_area.corrections.tool, self.merge_area.corrections.stroke) = (None, None);
        }
        let n = s.settings.corrections.len();
        let c = &mut self.merge_area.corrections;
        c.selected = c.selected.filter(|i| *i < n);
        let Some(lay) = Lay::of(&s.report).filter(|_| !s.open) else { return };
        if c.tool.is_some() {
            self.merge_correct_draw(p, s, lay);
        }
        let limit = self.merge_within_step(&Of::stack(s, lay, self.merge_area.corrections.selected));
        self.merge_correction_limit(s, limit);
        let c = &self.merge_area.corrections;
        self.merge_within_photo(p, &Of::stack(s, lay, c.selected), c.tool.is_some(), |uv| lay.to_area(uv));
        let computing = self.merge_area.computing();
        let c = &mut self.merge_area.corrections;
        let shown = c.stroke.as_ref().map(|s| &s.mask).or_else(|| c.hovered.and_then(|i| s.settings.corrections.get(i)).map(|c| &c.mask));
        // (until its picture is there a stroke stays visible)
        let waiting = || c.selected.filter(|_| c.tool.is_some() && computing).and_then(|i| s.settings.corrections.get(i)).map(|c| &c.mask);
        if let Some(mask) = shown.or_else(waiting) {
            veil(&mut c.veil, p, lay, mask);
        }
    }

    fn merge_correct_draw(&mut self, p: &Photo, s: &Stack, lay: Lay) {
        let ctx = p.ui.ctx().clone();
        let over = p.ui.input(|i| i.pointer.hover_pos()).filter(|q| p.holds(*q) && (p.resp.hovered() || p.resp.dragged()));
        let at = self.merge_area.at;
        let c = &mut self.merge_area.corrections;
        if let Some(b) = masks_ui::brush_input(&ctx, c.brush, over.is_some()) {
            c.brush = b;
        }
        c.pointer = over.map(|q| p.uv(q)).or(c.pointer);
        let (alt, shift) = p.ui.input(|i| (i.modifiers.alt, i.modifiers.shift));
        if let Some(q) = p.resp.interact_pointer_pos().filter(|q| p.holds(*q) || c.stroke.is_some()).map(|q| lay.to_whole(p.uv(q))) {
            if p.resp.drag_started() || p.resp.clicked() {
                let target = c.selected.filter(|i| *i < s.settings.corrections.len());
                let mut mask = target.map_or_else(|| masks_ui::new_stroke(c.brush), |i| s.settings.corrections[i].mask.clone());
                // (nothing to erase from without a correction)
                let part = match (alt, target) {
                    (true, None) => None,
                    (true, _) => masks_ui::eraser_part(&mut mask, c.brush),
                    (false, _) => masks_ui::paint_part(&mut mask, 0, c.brush),
                };
                c.stroke = part.and_then(|part| {
                    let drawn = mask_parts::part_mut(&mut mask, part)?;
                    // ⇧-click: a straight line from the last point painted
                    let from = (shift && p.resp.clicked()).then(|| masks_ui::last_point(drawn)).flatten().map(|l| l.0);
                    // (a drag is told only after its first points: it began where the button went down)
                    let pressed = p.ui.input(|i| i.pointer.press_origin()).filter(|_| p.resp.drag_started()).map(|q| lay.to_whole(p.uv(q)));
                    *drawn = mask_parts::add_stroke(drawn, masks_ui::new_stroke(c.brush));
                    if let Mask::Brush { points, .. } = mask_parts::last_leaf(drawn) {
                        *points = from.into_iter().chain(pressed).chain([q]).collect();
                    }
                    mask.validate().is_ok().then_some(Stroke { target, mask, part, erases: alt })
                });
            }
            if p.resp.dragged() {
                if let Some(Mask::Brush { points, .. }) = c.stroke.as_mut().and_then(|s| mask_parts::part_mut(&mut s.mask, s.part)).map(mask_parts::last_leaf) {
                    if points.len() < 100_000 && points.last().is_none_or(|l| (l[0] - q[0]).hypot(l[1] - q[1]) > 0.001) {
                        points.push(q);
                    }
                }
                ctx.request_repaint();
            }
        }
        if let Some(pos) = over {
            let uv = p.uv(pos);
            let r = c.brush[0] * lay.short();
            let here = p.on_screen(uv);
            let rx = (p.on_screen([uv[0] + r / p.full[0], uv[1]]) - here).length();
            let ry = (p.on_screen([uv[0], uv[1] + r / p.full[1]]) - here).length();
            let ring = p.painter.with_clip_rect(p.rect.intersect(p.avail));
            masks_ui::brush_ring(&ring, pos, 0.5 * (rx + ry), c.brush[1], c.stroke.as_ref().map_or(alt && c.selected.is_some(), |s| s.erases));
            crate::brush_wheel::hint(&ring, pos, 0.5 * (rx + ry), &crate::brush_wheel::size_pct(c.brush[0]), Some(&crate::brush_wheel::hardness_pct(c.brush[1])));
        }
        if p.resp.clicked() || p.resp.drag_stopped() {
            if let Some(stroke) = self.merge_area.corrections.stroke.take() {
                self.merge_stroke_done(s, lay, stroke, at);
            }
        }
    }

    /// The button is up: the stroke becomes a correction, or part of the one chosen.
    fn merge_stroke_done(&mut self, s: &Stack, lay: Lay, stroke: Stroke, at: usize) {
        if let Some(i) = stroke.target {
            if empty(&stroke.mask) {
                return;
            }
            self.merge_corrections_change(s, |c| c[i].mask = stroke.mask);
            return;
        }
        let c = &self.merge_area.corrections;
        let range = match c.tool {
            Some(Tool::Restack) => c.range.or_else(|| self.depths_under(s, lay, &stroke.mask)).unwrap_or((0, s.n() - 1)),
            _ => (at, at),
        };
        let within = c.within.next();
        self.merge_corrections_change(s, |c| c.push(Correction { from: range.0, to: range.1, mask: stroke.mask, off: false, within }));
        self.merge_area.corrections.selected = Some(s.settings.corrections.len());
    }

    /// Stack a round place (fractions of the whole picture) again from `range`, as a click of the brush there would.
    pub(crate) fn merge_restack_place(&mut self, s: &Stack, at: [f32; 2], radius: f32, range: (usize, usize)) {
        let mask = Mask::Brush { points: vec![at], radius, hardness: masks_ui::BRUSH[1], flow: 1.0, density: 1.0, auto: None };
        self.merge_corrections_change(s, |c| c.push(Correction { from: range.0, to: range.1, mask, off: false, within: None }));
    }

    /// Take the brush up with the bracket set.
    pub(crate) fn merge_restack_with(&mut self, range: (usize, usize)) {
        self.merge_area.corrections.put_down();
        self.merge_correct(if range.0 == range.1 { Tool::Paint } else { Tool::Restack });
        let m = &mut self.merge_area;
        if range.0 == range.1 {
            (m.at, m.follow) = (range.0, true);
        } else {
            m.corrections.range = Some(range);
        }
    }

    /// The bracket around the depths under the strokes of `mask`.
    fn depths_under(&self, s: &Stack, lay: Lay, mask: &Mask) -> Option<(usize, usize)> {
        const EDGE: f32 = 512.0;
        let f = EDGE / lay.whole[2].max(lay.whole[3]);
        let (w, h) = (((lay.whole[2] * f) as usize).max(1), ((lay.whole[3] * f) as usize).max(1));
        let c = Correction { from: 0, to: 0, mask: mask.clone(), off: false, within: None };
        let weights = c.weights(w, h, raw::Region { x: 0, y: 0, w, h }).ok()?;
        self.depths_around(s, |uv| {
            let q = lay.to_whole(uv);
            let (x, y) = ((q[0] * w as f32) as usize, (q[1] * h as f32) as usize);
            x < w && y < h && weights[y * w + x] >= 0.5
        })
    }

    /// The part "Korrekturen" of the right fach.
    pub(crate) fn merge_corrections_part(&mut self, ui: &mut egui::Ui, s: &Stack) {
        let can = !s.locked();
        let w = lr::visible_width(ui);
        ui.add_enabled_ui(can, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let tools = [(Tool::Restack, crate::tr("Neu stapeln"), "Stelle neu stapeln", "ma_restack"), (Tool::Paint, crate::tr("Malen"), "Aus einer Aufnahme malen", "ma_paint")];
                for (tool, name, tip, key) in tools {
                    let on = self.merge_area.corrections.tool == Some(tool);
                    let r = ui.add(egui::Button::new(egui::RichText::new(name).color(if on { lr::TEXT_STRONG() } else { lr::TEXT() })).selected(on).min_size(egui::vec2(((w - 6.0) / 2.0).floor(), 24.0)));
                    lr::tip_key(ui, &r, tip, key);
                    if r.clicked() {
                        self.merge_correct(tool);
                    }
                }
            });
        });
        ui.add_space(4.0);
        if let Some(lay) = Lay::of(&s.report) {
            let of = Of::stack(s, lay, self.merge_area.corrections.selected);
            let limit = ui.add_enabled_ui(can, |ui| self.merge_within_row(ui, &of)).inner;
            self.merge_correction_limit(s, limit);
        }
        if self.merge_area.corrections.tool.is_some() {
            ui.add_space(4.0);
            let b = &mut self.merge_area.corrections.brush;
            let (mut size, mut hard) = (b[0] * 100.0, b[1] * 100.0);
            if lr::slider_plain_log_f32(ui, "Größe", &mut size, 0.1..=50.0, masks_ui::BRUSH[0] * 100.0, 0.1) {
                b[0] = (size / 100.0).clamp(0.001, 0.5);
            }
            if lr::slider_plain_f32(ui, "Härte", &mut hard, 0.0..=100.0, masks_ui::BRUSH[1] * 100.0, 1.0) {
                b[1] = (hard / 100.0).clamp(0.0, 1.0);
            }
        }
        ui.add_space(6.0);
        self.merge_area.corrections.hovered = None;
        if s.settings.corrections.is_empty() {
            focus_panel::small(ui, crate::tr("Keine").to_string());
            return;
        }
        for (i, c) in s.settings.corrections.iter().enumerate() {
            let chosen = self.merge_area.corrections.selected == Some(i);
            let (hovered, did) = row(ui, i, c, chosen, can);
            if hovered {
                self.merge_area.corrections.hovered = Some(i);
            }
            match did {
                Some(RowDid::Choose) => self.merge_correction_choose(s, i),
                Some(RowDid::Switch) => self.merge_corrections_change(s, |c| c[i].off = !c[i].off),
                Some(RowDid::Remove) => self.merge_correction_remove(i),
                None => {}
            }
        }
    }

    /// The state of the corrections for the trace line.
    pub(crate) fn merge_corrections_trace(&self, s: &Stack) -> String {
        let c = &self.merge_area.corrections;
        let list: Vec<String> = s.settings.corrections.iter().map(|c| format!("{}{}", range_text((c.from, c.to)), match (&c.within, c.off) {
            (_, true) => "(off)".to_string(),
            (Some(w), _) => format!("({:?})", w.side),
            _ => String::new(),
        })).collect();
        format!("tool={:?} bracket={} chosen={:?} corrections={list:?} far_first={:?}", c.tool, self.merge_bracket(s).filter(|_| c.selected.is_some() || c.held.is_some()).map_or("-".into(), range_text), c.selected.map(|i| i + 1), s.settings.far_first)
    }

    /// What the brush does, for the caption.
    pub(crate) fn merge_corrections_caption(&self, s: &Stack) -> Option<String> {
        if self.merge_area.corrections.within.searching() {
            return Some(crate::tr(crate::analysis_progress::SUBJECT).to_string());
        }
        self.merge_area.corrections.tool.filter(|_| !s.open)?;
        Some(match self.merge_bracket(s) {
            Some((a, b)) if a == b => crate::trf!("Aufnahme {n}", n = a + 1),
            Some(r) => crate::trf!("Aufnahmen {r}", r = range_text(r)),
            None => crate::tr("Stelle neu stapeln").to_string(),
        })
    }
}

fn veil(kept: &mut Option<(u64, egui::TextureHandle)>, p: &Photo, lay: Lay, mask: &Mask) {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (masks_ui::stamp(mask), lay.whole.map(|v| v as u32)).hash(&mut h);
    let stamp = h.finish();
    if kept.as_ref().is_none_or(|k| k.0 != stamp) {
        let f = 640.0 / lay.whole[2].max(lay.whole[3]);
        let (w, h) = (((lay.whole[2] * f).round() as usize).max(1), ((lay.whole[3] * f).round() as usize).max(1));
        let c = Correction { from: 0, to: 0, mask: mask.clone(), off: false, within: None };
        let Ok(weights) = c.weights(w, h, raw::Region { x: 0, y: 0, w, h }) else { return };
        let pixels = weights.iter().map(|v| masks_ui::Overlay::Red.pixel(*v)).collect();
        *kept = Some((stamp, p.ui.ctx().load_texture("merge-correction", egui::ColorImage::new([w, h], pixels), egui::TextureOptions::LINEAR)));
    }
    let Some((_, tex)) = kept else { return };
    let from = lay.to_area([0.0, 0.0]);
    let src = [from[0] * p.full[0], from[1] * p.full[1], lay.whole[2] / lay.area[2] * p.full[0], lay.whole[3] / lay.area[3] * p.full[1]];
    crate::paint_src_quad(&p.painter.with_clip_rect(p.painter.clip_rect().intersect(p.rect)), tex.id(), src, p.frame, p.rect, egui::Color32::WHITE);
}

enum RowDid {
    Choose,
    Switch,
    Remove,
}

/// A correction in the list: switch, what it is, its frames, remove. Is the pointer over it, and what was clicked?
fn row(ui: &mut egui::Ui, i: usize, c: &Correction, chosen: bool, can: bool) -> (bool, Option<RowDid>) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(lr::visible_width(ui), 26.0), egui::Sense::hover());
    let resp = ui.interact(rect, ui.scope_id().with(("correction", i)), egui::Sense::click());
    let over = ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| rect.contains(p)) && ui.ctx().layer_id_at(rect.center()) == Some(ui.layer_id());
    let p = ui.painter().clone();
    if chosen || over {
        p.rect_filled(rect, 0.0, if chosen { lr::gray(0x2e) } else { lr::gray(0x22) });
    }
    if chosen {
        p.rect_filled(Rect::from_min_size(rect.min, egui::vec2(2.0, rect.height())), 0.0, lr::BLUE());
    }
    let mut did = resp.clicked().then_some(RowDid::Choose);
    let cell = Rect::from_min_size(egui::pos2(rect.left() + 8.0, rect.center().y - lr::SWITCH_CELL.y / 2.0), lr::SWITCH_CELL);
    let mut on = !c.off;
    if ui.scope_builder(egui::UiBuilder::new().max_rect(cell).id_salt(("correction-on", i)), |ui| ui.add_enabled_ui(can, |ui| lr::switch(ui, &mut on)).inner).inner {
        did = Some(RowDid::Switch);
    }
    let color = if c.off { lr::TEXT_DIM() } else { lr::TEXT() };
    let font = egui::FontId::proportional(lr::UI_SIZE);
    let name = if c.single().is_some() { crate::tr("Gemalt") } else { crate::tr("Neu gestapelt") };
    let end = Rect::from_center_size(egui::pos2(rect.right() - 14.0, rect.center().y), egui::vec2(24.0, 24.0));
    let range = p.layout_no_wrap(range_text((c.from, c.to)), font.clone(), color);
    let at = egui::pos2(end.left() - 6.0 - range.size().x, rect.center().y - range.size().y / 2.0);
    let name = lr::middle_ellipsis_font(&p, name, &font, at.x - cell.right() - 16.0);
    p.text(egui::pos2(cell.right() + 8.0, rect.center().y), egui::Align2::LEFT_CENTER, name, font, color);
    p.galley(at, range, color);
    let x = ui.scope_builder(egui::UiBuilder::new().max_rect(end).id_salt(("correction-x", i)), |ui| lr::ghost_icon_button(ui, lr::Icon::X, 24.0, 12.0, false, can)).inner;
    lr::hover_tip(ui, &x, &if chosen { lr::with_shortcut("Löschen", "ma_remove") } else { crate::tr("Löschen").to_string() });
    if x.clicked() {
        did = Some(RowDid::Remove);
    }
    (over, did)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bracket_lies_around_the_depths() {
        assert_eq!(around(vec![5; 50], 10), Some((4, 6)));
        // a few places of the ground behind do not count
        assert_eq!(around([vec![5; 80], vec![9; 20]].concat(), 10), Some((4, 6)));
        assert_eq!(around([vec![1; 50], vec![6; 50]].concat(), 10), Some((0, 7)));
        assert_eq!(around(vec![0, 0, 9, 9], 10), Some((0, 9)));
        assert_eq!(around(Vec::new(), 10), None);
    }

    #[test]
    fn the_handles_never_cross() {
        assert_eq!(dragged((3, 6), false, 1), (1, 6));
        assert_eq!(dragged((3, 6), false, 9), (6, 6), "one frame: painted");
        assert_eq!(dragged((3, 6), true, 8), (3, 8));
        assert_eq!(dragged((3, 6), true, 0), (3, 3));
    }

    #[test]
    fn a_place_keeps_its_place_when_the_border_changes() {
        let lay = |area| Lay { whole: [10.0, 20.0, 400.0, 300.0], area };
        let (crop, fill) = (lay([50.0, 40.0, 300.0, 200.0]), lay([10.0, 20.0, 400.0, 300.0]));
        let q = crop.to_whole([0.5, 0.5]);
        assert_eq!(q, [0.475, 0.4]);
        assert_eq!(fill.to_area(q), q);
        let back = crop.to_area(q);
        assert!((back[0] - 0.5).abs() < 1e-6 && (back[1] - 0.5).abs() < 1e-6);
    }
}
