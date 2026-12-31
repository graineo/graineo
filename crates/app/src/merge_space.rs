//! "Raum" of the merge area: the result taken apart into the frames it was made of. Every frame of the focus stack is a
//! flat sheet with only the part it made sharp; they float one behind the other in a cube. "Abstand" pushes them
//! together, on the way they bend to the depth map, and pushed together they are the closed surface of the thing.
//! Scrolling goes through the frames, dragging turns the cube, a click takes the sheet under the pointer.
//!
//! This module owns the state and draws. The sheets are cut once per result beside the window
//! (`merge_space_sheets.rs`, their calm depth `merge_space_depth.rs`), and once more when the module "Tiefe" has said what
//! is near and far in the picture (`merge_space_nearness.rs`, `merge_space_form.rs`); the new ones fade in. Where they
//! stand is in `merge_space_shape.rs`; turning and pushing only move the corners of textured meshes.
//! "Nur Motiv" shows the subject the corrections know (`merge_within.rs`). To take the view out: the files `merge_space*.rs`,
//! `Look::Space` and its branches in `merge_area.rs` and `merge_area_panels.rs`.

use eframe::egui;
use egui::{Color32, Pos2, Rect};
use engine::shown_pixels::ShownPixels;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use sysdirs::clock::Instant;

use crate::focus_panel;
use crate::lr;
use crate::merge_space_nearness::{Form, Nearness};
use crate::merge_space_shape::{mix, smooth, Camera, Shape, Slabs, View};
use crate::merge_space_sheets::{Extent, Sheets, Source};

/// Light on the sheets that are not the chosen one, and on those not under the pointer while none is chosen.
const DIMMED: f32 = 0.66;
const BESIDE: f32 = 0.75;
/// Light on the sheets under the pointer while another one is chosen.
const POINTED: f32 = 0.85;
/// How much of that remains on the closed surface.
const DIMMED_TOGETHER: f32 = 0.4;
/// Seconds the photo takes to come apart.
const OPENING: f32 = 1.1;
/// Seconds sheets cut anew take to stand in for those before.
const FADE: f32 = 0.6;
/// Points of scrolling through a whole stack.
const FLIGHT: f32 = 1400.0;
/// Points beside a sheet that still count as on it.
const BESIDE_SHEET: f32 = 5.0;

struct Cut {
    /// the result they show
    key: String,
    sheets: Sheets,
    slabs: Slabs,
    tex: egui::TextureHandle,
}

/// What the sheets were cut from.
#[derive(Clone)]
struct Made {
    key: String,
    /// kept, so that its address stays its own
    rgb: Arc<Vec<u8>>,
    used: Vec<usize>,
    extent: Extent,
    form: Option<Arc<Nearness>>,
}

impl Made {
    fn is(&self, s: &Scene, shown: &ShownPixels, form: &Option<Arc<Nearness>>) -> bool {
        self.key == s.key && Arc::ptr_eq(&self.rgb, &shown.rgb) && self.used == s.used && self.extent == s.extent && self.form.as_ref().map(Arc::as_ptr) == form.as_ref().map(Arc::as_ptr)
    }
}

type Answer = Option<(Sheets, egui::ColorImage, Slabs)>;

pub(crate) struct Space {
    made: Option<Made>,
    /// a thread is at it: here comes its answer
    making: Option<Arc<Mutex<Option<Answer>>>>,
    cut: Option<Cut>,
    /// the sheets before, while the new ones fade in, and how far that is (0 … 1)
    before: Option<Cut>,
    faded: f32,
    form: Form,
    n: usize,
    view: View,
    /// "Abstand", 0 together … 100 apart
    spacing: f32,
    /// "Nur Motiv"
    pub only_subject: bool,
    /// the user went to a frame: it stands out (before that all are alike)
    chosen: bool,
    choice: f32,
    /// frame at hand, in between while flying: where it is and where it goes
    at: f32,
    to: f32,
    scrolled: Option<Instant>,
    /// 0 the photo as it stands … 1 the cube
    open: f32,
    /// window frame it was drawn last
    drawn: u64,
    pointed: Option<usize>,
    /// per slab: how much it is the one under the pointer
    glow: Vec<f32>,
}

impl Default for Space {
    fn default() -> Space {
        Space { made: None, making: None, cut: None, before: None, faded: 1.0, form: Form::default(), n: 0, view: View::default(), spacing: Space::APART, only_subject: true, chosen: false, choice: 0.0, at: 0.0, to: 0.0, scrolled: None, open: 0.0, drawn: 0, pointed: None, glow: Vec::new() }
    }
}

/// What the area hands over.
pub(crate) struct Scene<'a> {
    pub avail: Rect,
    /// the area beside the ruler
    pub stage: Rect,
    /// where the photo stands
    pub photo: Rect,
    pub key: &'a str,
    /// the result as developed
    pub shown: Option<&'a ShownPixels>,
    pub n: usize,
    pub used: Vec<usize>,
    pub extent: Extent,
    pub at: usize,
    /// the first frame is the near one
    pub near_first: bool,
    /// no motion: everything is there at once
    pub still: bool,
}

/// Towards `to` by the time passed; `true` while it is on the way.
fn ease(x: &mut f32, to: f32, speed: f32, dt: f32) -> bool {
    if (to - *x).abs() < 0.004 {
        *x = to;
        return false;
    }
    *x += (to - *x) * (1.0 - (-speed * dt).exp());
    true
}

impl Space {
    /// "Abstand" as the view opens, and at most: the sheets stand apart and the thing is still seen as a whole.
    pub const APART: f32 = 100.0;

    pub fn ready(&self) -> bool {
        self.cut.is_some()
    }

    pub fn spacing(&mut self) -> &mut f32 {
        &mut self.spacing
    }

    /// A frame was chosen (in the room, by key, at the ruler or in the list).
    pub fn choose(&mut self) {
        self.chosen = true;
    }

    pub fn chosen(&self) -> bool {
        self.chosen
    }

    /// Frame of the place under the pointer.
    pub fn pointed(&self) -> Option<usize> {
        self.pointed
    }

    /// Have the sheets cut when the result, its picture or the frames in use are others. Until the new ones are there
    /// the ones before stay.
    fn prepare(&mut self, ctx: &egui::Context, s: &Scene) {
        self.n = s.n;
        let answer = self.making.as_ref().and_then(|m| lock(m).take());
        if let Some(answer) = answer {
            self.making = None;
            // (never one photo fading into another)
            let key = self.made.as_ref().map(|m| m.key.clone()).unwrap_or_default();
            self.before = self.cut.take().filter(|c| !s.still && c.key == key);
            self.faded = 0.0;
            self.cut = answer.map(|(sheets, image, slabs)| Cut { key, tex: ctx.load_texture("stack-space", image, egui::TextureOptions::LINEAR), sheets, slabs });
        }
        let Some(shown) = s.shown.filter(|_| self.making.is_none()) else { return };
        let form = self.form.get(s.key, &s.used, shown);
        if self.made.as_ref().is_some_and(|m| m.is(s, shown, &form)) {
            // (asked only when there is something to look at)
            self.form.look(ctx, s.key, &s.used, shown);
            return;
        }
        let Some((depth, size)) = focus_panel::with_depth(s.key, |d, w, h| (d.to_vec(), [w, h])) else {
            // (the map comes with the result, or a moment later)
            ctx.request_repaint_after(Duration::from_millis(300));
            return;
        };
        self.made = Some(Made { key: s.key.to_string(), rgb: shown.rgb.clone(), used: s.used.clone(), extent: s.extent.clone(), form: form.clone() });
        let source = Source { shown: shown.clone(), depth, size, n: s.n, used: s.used.clone(), extent: s.extent.clone(), form };
        let place = Arc::new(Mutex::new(None));
        self.making = Some(place.clone());
        let ctx = ctx.clone();
        sysdirs::thread::spawn(move || {
            let t = Instant::now();
            let made = Sheets::new(&source).map(|(sheets, image)| { let slabs = Slabs::new(source.n, &sheets.frames()); (sheets, image, slabs) });
            if let Some((sheets, image, slabs)) = &made {
                let ms = t.elapsed().as_millis();
                let (parts, own, whole) = sheets.wholeness(|i| slabs.of(i));
                engine::log(&format!("merge space: {} pieces of {} frames in {} x {}, {ms} ms; {parts} parts on {} sheets, {:.0} % in the largest of each, {:.0} % in one", sheets.len(), source.used.len(), image.size[0], image.size[1], slabs.count(), own * 100.0, whole * 100.0));
            }
            *lock(&place) = Some(made);
            ctx.request_repaint();
        });
    }

    /// Draw the cube over the photo area; returns the frame the user went to.
    pub fn show(&mut self, ctx: &egui::Context, s: &Scene) -> Option<usize> {
        let now = ctx.cumulative_frame_nr();
        if now > self.drawn + 2 {
            // the view was opened: out of the photo, with all sheets alike
            (self.open, self.chosen, self.choice, self.pointed) = (0.0, false, 0.0, None);
            (self.at, self.to, self.scrolled) = (s.at as f32, s.at as f32, None);
            self.form.opened();
        }
        self.drawn = now;
        self.prepare(ctx, s);
        // (until then the photo is on screen)
        self.cut.as_ref()?;
        let area = egui::Area::new(egui::Id::unique("merge-space")).order(egui::Order::Middle).fixed_pos(s.avail.min).constrain(false);
        area.show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(s.avail.size(), egui::Sense::click_and_drag());
            let mut went = self.input(ctx, &resp, s);
            self.animate(ctx, s.still);
            let cut = self.cut.as_ref()?;
            let (shape, cam) = self.stand(cut, s);
            let hit = |p: Pos2| self.hit(cut, &shape, &cam, p);
            let pointed = resp.hover_pos().filter(|_| !resp.dragged() && self.open >= 1.0).and_then(hit);
            let clicked = resp.interact_pointer_pos().filter(|_| resp.clicked()).map(hit);
            let p = ui.painter().with_clip_rect(rect);
            ground(&p, rect, s.stage, smooth(0.0, 0.7, self.open));
            if let Some(before) = &self.before {
                let (shape, cam) = self.stand(before, s);
                self.paint(&p, before, &shape, &cam, s.near_first, 1.0 - smooth(0.5, 1.0, self.faded));
            }
            let there = if self.before.is_some() { smooth(0.0, 0.6, self.faded) } else { 1.0 };
            self.paint(&p, cut, &shape, &cam, s.near_first, there);
            if self.pointed != pointed {
                self.pointed = pointed;
                ctx.request_repaint();
            }
            if let Some(hit) = clicked {
                // beside the sheets: all alike again
                self.chosen = hit.is_some();
                if let Some(i) = hit {
                    self.to = i as f32;
                    went = Some(i);
                }
                ctx.request_repaint();
            }
            went
        })
        .inner
    }

    fn input(&mut self, ctx: &egui::Context, resp: &egui::Response, s: &Scene) -> Option<usize> {
        // (gone to another frame elsewhere: a key, the ruler, the list)
        if self.to.round() as usize != s.at {
            self.to = s.at as f32;
        }
        if resp.double_clicked() {
            self.view = View::default();
        } else if resp.dragged() {
            self.view.turn(resp.drag_delta() * 0.25);
        }
        let mut went = None;
        if resp.hovered() {
            let (scroll, pinch) = ctx.input(|i| (i.smooth_scroll_delta, i.zoom_delta()));
            self.view.zoom = (self.view.zoom * pinch).clamp(0.5, 4.0);
            // (always into the picture, whichever end is the near one)
            let by = -(scroll.x + scroll.y) * self.n as f32 / FLIGHT * if s.near_first { 1.0 } else { -1.0 };
            if by != 0.0 {
                let to = (self.to + by).clamp(0.0, self.n.saturating_sub(1) as f32);
                went = (to.round() != self.to.round()).then_some(to.round() as usize);
                (self.to, self.scrolled, self.chosen) = (to, Some(Instant::now()), true);
            }
        }
        // the flight ends on a frame, not between two
        if let Some(t) = self.scrolled {
            const REST: Duration = Duration::from_millis(140);
            if t.elapsed() >= REST {
                (self.to, self.scrolled) = (self.to.round(), None);
            } else {
                ctx.request_repaint_after(REST);
            }
        }
        went
    }

    fn animate(&mut self, ctx: &egui::Context, still: bool) {
        let slabs = self.cut.as_ref().map_or(0, |c| c.slabs.count());
        let pointed = self.pointed.and_then(|i| self.cut.as_ref().map(|c| c.slabs.of(i)));
        self.glow.resize(slabs, 0.0);
        // (still: long enough for everything to arrive)
        let dt = if still { 1e3 } else { ctx.input(|i| i.stable_dt).min(0.05) };
        let choice = self.chosen as u8 as f32;
        let mut moving = ease(&mut self.at, self.to, 11.0, dt) | ease(&mut self.choice, choice, 12.0, dt);
        for (k, g) in self.glow.iter_mut().enumerate() {
            moving |= ease(g, (pointed == Some(k)) as u8 as f32, 16.0, dt);
        }
        if self.before.is_some() {
            self.faded += dt / FADE;
            if self.faded >= 1.0 {
                self.before = None;
            }
            moving = true;
        }
        if self.open < 1.0 {
            self.open = (self.open + dt / OPENING).min(1.0);
            moving = true;
        }
        if moving {
            ctx.request_repaint();
        }
    }

    /// Where everything stands at this moment.
    fn stand<'a>(&self, cut: &'a Cut, s: &Scene) -> (Shape<'a>, Camera) {
        // the photo turns first, then the sheets part
        let turned = smooth(0.0, 0.75, self.open);
        let apart = self.spacing / Space::APART * smooth(0.25, 1.0, self.open);
        let shape = Shape::new(&cut.slabs, apart, turned, s.near_first);
        let room = Rect::from_min_max(s.stage.min + egui::vec2(20.0, 58.0), s.stage.max - egui::vec2(20.0, 58.0));
        let room = if room.is_positive() { room } else { s.stage };
        let cam = Camera::fitted(&shape, cut.sheets.high, &self.view, room, s.photo, turned);
        // zoomed in, the chosen sheet comes to the middle
        let near = (self.view.zoom - 1.0).clamp(0.0, 1.0) * self.choice * turned;
        let z = shape.own(self.at);
        (shape, cam.towards([0.0, 0.0, z], room.center(), near))
    }

    /// How much `frame` is the one at hand.
    fn at_hand(&self, frame: usize) -> f32 {
        (1.0 - (frame as f32 - self.at).abs()).max(0.0) * self.choice
    }

    fn light(&self, slab: usize, frame: usize) -> f32 {
        let (glow, any) = (self.glow.get(slab).copied().unwrap_or(0.0), self.glow.iter().copied().fold(0.0, f32::max));
        let alike = 1.0 - (1.0 - BESIDE) * (any - glow).max(0.0);
        let chosen = mix(mix(DIMMED, POINTED, glow), 1.0, self.at_hand(frame));
        mix(alike, chosen, self.choice)
    }

    /// `there`: how much of it all shows.
    fn paint(&self, p: &egui::Painter, cut: &Cut, shape: &Shape, cam: &Camera, near_first: bool, there: f32) {
        let high = cut.sheets.high;
        let shown = smooth(0.2, 0.8, self.open) * there;
        let pane = |z: f32| [[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]].map(|c| cam.project([c[0], c[1] * high, z]));
        // pushed together the thing stands for itself: only the cube around it stays
        let inner = (1.0 - shape.bent) * shown;
        let line = |strength: f32| lr::TEXT_DIM().gamma_multiply(strength);
        let ends = [0, self.n.saturating_sub(1)].map(|i| pane(shape.flat(i, 0.0)));
        let outer = mix(0.2, 0.42, 1.0 - shape.bent) * shown;
        let hand = shape.own(self.at);
        let mut hand_drawn = self.choice <= 0.0;
        let mut slab_drawn = None;
        let end = |k: usize| p.add(egui::Shape::closed_line(ends[k].to_vec(), egui::Stroke::new(1.0, line(outer * shape.fanned.max(shape.bent)))));
        end(near_first as usize);
        let ahead = |z: f32| if near_first { z < hand } else { z > hand };
        // (the frame of a slab gives way to that of its frame at hand)
        let hand_of = |slab: usize| if cut.slabs.of(self.at.round() as usize) == slab { self.choice } else { 0.0 };
        for i in shape.far_to_near(self.n, |i| self.at_hand(i)) {
            let slab = cut.slabs.of(i);
            let z = shape.flat(i, self.at_hand(i));
            // (a sheet at the very place of the frame at hand belongs behind its frame)
            if !hand_drawn && ahead(z) && self.at_hand(i) < 0.5 {
                self.paint_hand(p, pane(hand), there);
                hand_drawn = true;
            }
            // its frame: one for a slab, or one for each when they stand by themselves
            let glow = self.glow.get(slab).copied().unwrap_or(0.0);
            if slab_drawn != Some(slab) {
                slab_drawn = Some(slab);
                let corners = pane(shape.flat(i, 0.0));
                p.add(egui::Shape::convex_polygon(corners.to_vec(), line(0.02 * inner * (1.0 + glow)), egui::Stroke::NONE));
                p.add(egui::Shape::closed_line(corners.to_vec(), egui::Stroke::new(1.0, line(0.42 * inner * (1.0 - hand_of(slab))).lerp_to_gamma(lr::TEXT().gamma_multiply(0.8 * inner), glow))));
            }
            let light = mix(1.0, self.light(slab, i), mix(1.0, DIMMED_TOGETHER, shape.bent));
            // on a light ground a dimmed sheet lets the ground through; on the closed surface that would show the seams
            let solid = if lr::IMAGE_BG().r() > 0x80 { mix(light, 1.0, smooth(0.0, 0.6, shape.bent)) } else { 1.0 };
            let [l, a] = [light, solid].map(|v| (255.0 * v * there) as u8);
            let color = Color32::from_rgba_premultiplied(l, l, l, a);
            let mut mesh = egui::Mesh::with_texture(cut.tex.id());
            for q in cut.sheets.of(i) {
                let k = mesh.vertices.len() as u32;
                mesh.vertices.extend(corners(&q.at, high, shape, z, &q.corners, cam).into_iter().zip([q.uv.left_top(), q.uv.right_top(), q.uv.left_bottom(), q.uv.right_bottom()]).map(|(pos, uv)| egui::epaint::Vertex { pos, uv, color }));
                mesh.indices.extend([k, k + 1, k + 3, k, k + 3, k + 2]);
            }
            if !mesh.is_empty() {
                p.add(egui::Shape::mesh(mesh));
            }
        }
        if !hand_drawn {
            self.paint_hand(p, pane(hand), there);
        }
        for (a, b) in ends[0].into_iter().zip(ends[1]) {
            p.line_segment([a, b], egui::Stroke::new(1.0, line(outer)));
        }
        end(!near_first as usize);
    }

    /// The frame around the sheet at hand.
    fn paint_hand(&self, p: &egui::Painter, corners: [Pos2; 4], there: f32) {
        p.add(egui::Shape::closed_line(corners.to_vec(), egui::Stroke::new(1.5, lr::GOLD().gamma_multiply(self.choice * there))));
    }

    /// The frame that made the place under `p` sharp: that of the nearest sheet there.
    fn hit(&self, cut: &Cut, shape: &Shape, cam: &Camera, p: Pos2) -> Option<usize> {
        let mut beside = None;
        for i in shape.far_to_near(self.n, |i| self.at_hand(i)).into_iter().rev() {
            let z = shape.flat(i, self.at_hand(i));
            for q in cut.sheets.of(i) {
                let [a, b, c, d] = corners(&q.at, cut.sheets.high, shape, z, &q.corners, cam);
                if !Rect::from_points(&[a, b, c, d]).expand(BESIDE_SHEET).contains(p) {
                    continue;
                }
                let own = |p: Pos2| {
                    let t = within(p, [a, b, d]).map(|(u, v)| egui::vec2(u + v, v)).or_else(|| within(p, [a, c, d]).map(|(u, v)| egui::vec2(v, u + v)))?;
                    (cut.sheets.owner(q.at.min + t * q.at.size()) == Some(i)).then_some(())
                };
                if own(p).is_some() {
                    return Some(i);
                }
                let around = [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)];
                if beside.is_none() && around.iter().any(|(x, y)| own(p + egui::vec2(*x, *y) * BESIDE_SHEET).is_some()) {
                    beside = Some(i);
                }
            }
        }
        beside
    }
}

/// The corners of a piece on screen.
fn corners(at: &Rect, high: f32, shape: &Shape, flat: f32, sharp: &[f32; 4], cam: &Camera) -> [Pos2; 4] {
    let places = [at.left_top(), at.right_top(), at.left_bottom(), at.right_bottom()];
    std::array::from_fn(|k| cam.project([places[k].x - 0.5, (places[k].y - 0.5) * high, shape.place(flat, sharp[k])]))
}

/// Where `p` lies in the triangle: shares of the second and the third corner.
fn within(p: Pos2, [a, b, c]: [Pos2; 3]) -> Option<(f32, f32)> {
    let (e, f, g) = (b - a, c - a, p - a);
    let area = e.x * f.y - e.y * f.x;
    if area.abs() < 1e-6 {
        return None;
    }
    let (u, v) = ((g.x * f.y - g.y * f.x) / area, (e.x * g.y - e.y * g.x) / area);
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0).then_some((u, v))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The room: a little light in the middle, so that the sheets stand in something. `there`: how much of it covers the photo.
fn ground(p: &egui::Painter, rect: Rect, stage: Rect, there: f32) {
    let edge = lr::IMAGE_BG();
    p.rect_filled(rect, 0.0, edge.gamma_multiply(there));
    let middle = edge.lerp_to_gamma(lr::gray(0x3a), 0.3);
    const SIDES: u32 = 48;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(stage.center(), middle.gamma_multiply(there));
    for k in 0..SIDES {
        let (s, c) = (k as f32 / SIDES as f32 * std::f32::consts::TAU).sin_cos();
        mesh.colored_vertex(stage.center() + egui::vec2(c * stage.width(), s * stage.height()) * 0.62, edge.gamma_multiply(there));
        mesh.add_triangle(0, 1 + k, 1 + (k + 1) % SIDES);
    }
    p.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_space_sheets::tests::source;

    /// A plane from the first frame on the left to the last on the right, seen from the front.
    fn scene(n: usize) -> (Space, Cut, egui::Context) {
        let ctx = egui::Context::default();
        let used: Vec<usize> = (0..n).collect();
        let (sheets, image) = Sheets::new(&source(n, used.clone(), |x, _| [x, 1.0])).unwrap();
        let cut = Cut { key: String::new(), sheets, slabs: Slabs::new(n, &used), tex: ctx.load_texture("t", image, egui::TextureOptions::LINEAR) };
        (Space { n, open: 1.0, ..Default::default() }, cut, ctx)
    }

    fn front() -> Camera {
        Camera::new(egui::pos2(400.0, 300.0), 600.0, &View { yaw: 0.0, pitch: 0.0, zoom: 1.0 })
    }

    #[test]
    fn a_place_on_screen_leads_to_the_frame_that_made_it() {
        let (space, cut, _ctx) = scene(10);
        for spacing in [0.0, 0.5, 1.0] {
            let shape = Shape::new(&cut.slabs, spacing, 1.0, true);
            for i in [0usize, 4, 9] {
                let x = ((i as f32 / 9.0).clamp(0.02, 0.98) - 0.5, 0.02);
                let p = front().project([x.0, x.1, shape.place(shape.flat(i, 0.0), i as f32)]);
                assert_eq!(space.hit(&cut, &shape, &front(), p), Some(i), "{spacing}");
            }
            assert_eq!(space.hit(&cut, &shape, &front(), egui::pos2(5.0, 5.0)), None);
        }
    }

    #[test]
    fn all_sheets_are_drawn_whichever_is_at_hand() {
        let (mut space, cut, ctx) = scene(12);
        let count = |space: &Space| {
            let p = ctx.layer_painter(egui::LayerId::background());
            space.paint(&p, &cut, &Shape::new(&cut.slabs, 1.0, 1.0, true), &front(), true, 1.0);
            let mut pieces = 0;
            ctx.graphics(|g| if let Some(l) = g.get(egui::LayerId::background()) {
                pieces = l.all_entries().map(|e| if let egui::Shape::Mesh(m) = &e.shape { m.vertices.len() / 4 } else { 0 }).sum();
            });
            ctx.graphics_mut(|g| *g.entry(egui::LayerId::background()) = Default::default());
            pieces
        };
        assert_eq!(count(&space), cut.sheets.len());
        for at in [0.0, 5.5, 11.0] {
            (space.at, space.chosen, space.choice) = (at, true, 1.0);
            assert_eq!(count(&space), cut.sheets.len(), "{at}");
        }
    }

    #[test]
    fn all_are_alike_until_one_is_chosen() {
        let (mut space, cut, _ctx) = scene(12);
        space.glow = vec![0.0; cut.slabs.count()];
        assert!((0..12).all(|i| space.light(cut.slabs.of(i), i) == 1.0));
        (space.at, space.chosen, space.choice) = (5.0, true, 1.0);
        assert!((0..12).all(|i| (space.light(cut.slabs.of(i), i) - if i == 5 { 1.0 } else { DIMMED }).abs() < 1e-6));
    }

    #[test]
    fn a_motion_ends() {
        let mut x = 0.0;
        assert!((0..200).any(|_| !ease(&mut x, 1.0, 11.0, 1.0 / 60.0)) && x == 1.0);
        let mut x = 0.0;
        ease(&mut x, 1.0, 11.0, 1e3);
        assert!(!ease(&mut x, 1.0, 11.0, 1e3) && x == 1.0);
    }
}
