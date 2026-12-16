//! The page overview of Print (P5a, `docs/plan-p5a-dunkelkammer-schiene.md`, step S7c, section 3.4): a fixed column of
//! 120 pt on the right with a small sheet for every page of the print, the page shown in the middle framed. It
//! replaces the part "Seiten" of the left fach (nothing twice). The column stands only with two pages or more; it
//! opens and closes softly, and a change of the page count has to last 0.3 s first, so typing in the grid's fields
//! does not make it flicker. F8 hides and shows it (remembered, `printPagesOpen`). A click on a sheet shows that
//! page, the column rolls along when the page is changed in the middle.
//!
//! The photos on the sheets are the library's small previews (`Library::thumbnail`), asked for only for the sheets in
//! view; nothing is computed for the others. Test hook `GRAINEO_PRINT_PAGES="hover=<n>;scroll=<pt>;off"`.

use eframe::egui;
use egui::{Color32, Pos2, Rect, Vec2};
use print::layout::Layout;
use print::template::Background;

use super::{PAPER_BLACK, PAPER_WHITE};
use crate::area_tray::AreaTray;
use crate::panel_zones::Side;
use crate::{lr, App};

/// Fixed width of the column (no grip).
pub(super) const WIDTH: f32 = 120.0;
/// A change of the page count has to last this long before the column opens or closes (seconds).
const DEBOUNCE: f64 = 0.3;
/// The setting that remembers "hidden by F8".
const KEY: &str = "printPagesOpen";
/// Highest a small sheet is drawn (points); the widest follows the column.
const SHEET_MAX_H: f32 = 110.0;

/// State of the column; owned by the room.
#[derive(Default)]
pub(super) struct PagesState {
    /// hidden with F8 (loaded from the settings on first use)
    hidden: Option<bool>,
    /// more than one page, as the column shows it (after the debounce)
    multi: Option<bool>,
    /// what the page count says now, and since when
    candidate: bool,
    since: f64,
    /// the page shown last frame (the column rolls to a changed one)
    last_page: Option<usize>,
    test: Test,
}

/// `GRAINEO_PRINT_PAGES`: read once.
#[derive(Default)]
struct Test {
    read: bool,
    hover: Option<usize>,
    scroll: Option<f32>,
    off: bool,
}

impl Test {
    fn parse(v: &str) -> Test {
        let mut t = Test { read: true, ..Default::default() };
        for part in v.split(';') {
            match part.trim().split_once('=') {
                Some(("hover", n)) => t.hover = n.trim().parse::<usize>().ok().map(|n| n.saturating_sub(1)),
                Some(("scroll", n)) => t.scroll = n.trim().parse().ok(),
                None if part.trim() == "off" => t.off = true,
                _ => {}
            }
        }
        t
    }
}

impl App {
    /// Is the column open this frame (the target of its slide)? `pages`: the page count of the layout.
    pub(super) fn print_pages_open(&mut self, ctx: &egui::Context, pages: usize) -> bool {
        let now = ctx.input(|i| i.time);
        let s = &mut self.print_room.pages;
        if !s.test.read {
            s.test = engine::env::var_os("GRAINEO_DATA_DIR").and(engine::env::var("GRAINEO_PRINT_PAGES").ok()).map_or(Test { read: true, ..Default::default() }, |v| Test::parse(&v));
            if s.test.off {
                s.hidden = Some(true);
            }
        }
        let hidden = *s.hidden.get_or_insert_with(|| !library::settings::value(KEY).as_bool().unwrap_or(true));
        let many = pages >= 2;
        let shown = match s.multi {
            // the first frame takes the count as it is
            None => {
                s.multi = Some(many);
                s.candidate = many;
                many
            }
            Some(shown) => {
                if many != s.candidate {
                    s.candidate = many;
                    s.since = now;
                }
                if s.candidate != shown {
                    if now - s.since >= DEBOUNCE {
                        s.multi = Some(s.candidate);
                    } else {
                        ctx.request_repaint_after(std::time::Duration::from_millis(100));
                    }
                }
                s.multi.unwrap_or(many)
            }
        };
        shown && !hidden
    }

    /// The user hid the page column (F8, Tab).
    pub(crate) fn print_pages_hidden(&self) -> bool {
        self.print_room.pages.hidden.unwrap_or(false)
    }

    /// F8: the column hidden or shown again (remembered).
    pub(crate) fn print_toggle_pages(&mut self) {
        let hidden = self.print_room.pages.hidden.unwrap_or(false);
        self.print_room.pages.hidden = Some(!hidden);
        library::settings::set(KEY, serde_json::json!(hidden));
    }

    /// The page overview in the panel on the right: the head on the window's ground ("SEITEN", the page shown out of
    /// all), the sheets in a card.
    pub(super) fn print_pages_panel(&mut self, ui: &mut egui::Ui, l: &Layout) {
        let n = l.pages.len();
        let shown = self.print_room.page.min(n.saturating_sub(1));
        let state = format!("{}/{}", shown + 1, n);
        let scroll = self.print_room.pages.test.scroll.take();
        let mut tab = 0usize;
        let mut go = None;
        AreaTray::new("print-pages", "Seiten", &[]).state(state, false).side(Side::Right).scroll_to(scroll).show_with(ui, &mut tab, self, |_, _| {}, None, |ui, _, _, app| go = app.print_pages_list(ui, l, shown));
        if let Some(k) = go {
            // the whole page in the middle again
            let room = &mut self.print_room;
            room.page = k;
            room.zoom = false;
            room.zoom2 = false;
            room.pan = Vec2::ZERO;
        }
    }

    /// The small sheets, one per row. Returns the page clicked.
    fn print_pages_list(&mut self, ui: &mut egui::Ui, l: &Layout, shown: usize) -> Option<usize> {
        let (pw, ph) = (l.width_mm as f32, l.height_mm as f32);
        let max_w = ui.available_width().min(100.0);
        let s = (max_w / pw).min(SHEET_MAX_H / ph);
        let size = Vec2::new(pw * s, ph * s);
        // the column rolls to a page changed after it was drawn once (not on its first frame: the test hook scrolls then)
        let changed = self.print_room.pages.last_page.is_some_and(|p| p != shown);
        self.print_room.pages.last_page = Some(shown);
        let hover = self.print_room.pages.test.hover;
        let paper = match l.background {
            Background::White => PAPER_WHITE,
            Background::Black => PAPER_BLACK,
        };
        let mut go = None;
        let mut wanted = Vec::new();
        for (k, page) in l.pages.iter().enumerate() {
            let (cell, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), size.y + 22.0), egui::Sense::click());
            if k == shown && changed {
                ui.scroll_to_rect(cell, Some(egui::Align::Center));
            }
            let active = k == shown;
            if ui.is_rect_visible(cell) {
                let sheet = Rect::from_center_size(Pos2::new(cell.center().x, cell.top() + 3.0 + size.y / 2.0), size);
                let p = ui.painter();
                p.rect_filled(sheet, 0.0, paper);
                for ph in &page.photos {
                    let rr = Rect::from_min_size(sheet.min + Vec2::new(ph.image.x as f32 * s, ph.image.y as f32 * s), Vec2::new(ph.image.w as f32 * s, ph.image.h as f32 * s));
                    let (image, file) = self.print_room.photos.get(ph.photo).map_or((0, 0), |q| (q.image, q.file));
                    match self.lib.thumbnail(file).map(|t| t.id()).filter(|_| file != 0) {
                        Some(tex) => {
                            let [u0, v0, u1, v1] = ph.crop.map(|v| v as f32);
                            // corners of the shown photo → texture coordinates (turned clockwise: (u, v) ↦ (v, 1 − u))
                            let uv = |u: f32, v: f32| if ph.turned { Pos2::new(v, 1.0 - u) } else { Pos2::new(u, v) };
                            let mut mesh = egui::Mesh::with_texture(tex);
                            for (pos, uv) in [(rr.left_top(), uv(u0, v0)), (rr.right_top(), uv(u1, v0)), (rr.right_bottom(), uv(u1, v1)), (rr.left_bottom(), uv(u0, v1))] {
                                mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: Color32::WHITE });
                            }
                            mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
                            p.add(egui::Shape::mesh(mesh));
                        }
                        None => {
                            // no preview yet: grey as the sheet in the middle, asked for once after drawing
                            if image != 0 {
                                wanted.push(image);
                            }
                            p.rect_filled(rr, 0.0, Color32::from_gray(0x80));
                        }
                    }
                }
                let hot = r.hovered() || hover == Some(k);
                if active || hot {
                    p.rect_stroke(sheet.expand(2.0), 0.0, egui::Stroke::new(if active { 2.0 } else { 1.0 }, if active { lr::TEXT_STRONG() } else { lr::TEXT_DIM() }), egui::StrokeKind::Outside);
                }
                p.text(Pos2::new(cell.center().x, sheet.bottom() + 6.0), egui::Align2::CENTER_TOP, (k + 1).to_string(), egui::FontId::monospace(lr::SMALL_SIZE), if active { lr::TEXT_STRONG() } else { lr::TEXT_DIM() });
            }
            lr::hover_tip(ui, &r, &crate::trf!("Seite {a} zeigen", a = k + 1));
            if r.clicked() {
                go = Some(k);
            }
        }
        self.print_room.wanted.extend(wanted);
        go
    }
}
