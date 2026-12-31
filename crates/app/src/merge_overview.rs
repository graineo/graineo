//! The overview of the merge area: the list of `merge_finder.rs` as large tiles over the middle, with what is open, what
//! was found in the folder and every merged photo by month or folder. It opens when nothing chosen can be merged, and
//! from the list of a stack. A click chooses, a double click opens; putting in order stays the library's.

use eframe::egui;
use egui::Rect;

use crate::area_tray::{AreaTray, PartOptions};
use crate::merge_finder::{Item, Note, Pick};
use crate::merge_kind::Kind;
use crate::merge_series::Group;
use crate::panel_zones::Side;
use crate::{lr, App};

/// A tile is at least this wide.
const CELL_W: f32 = 196.0;
const PAD: f32 = 6.0;
const NAME_H: f32 = 24.0;
const FOOT_H: f32 = 24.0;
const GAP: f32 = 8.0;
const HEAD_H: f32 = 38.0;
/// Frames shown on the right, and beside each other.
const FRAMES: usize = 12;
const COLUMNS: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Part {
    #[default]
    All,
    Open,
    Found,
    Done,
}

impl Part {
    const ALL: [(Part, &'static str); 4] = [(Part::All, "Alles"), (Part::Open, "Offen"), (Part::Found, "Im Ordner"), (Part::Done, "Fertig")];

    pub fn holds(self, g: Group) -> bool {
        match self {
            Part::All => true,
            Part::Open => matches!(g, Group::Open | Group::Selection),
            Part::Found => g == Group::Found,
            Part::Done => g == Group::Done,
        }
    }

    fn at(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum GroupBy {
    #[default]
    Month,
    Folder,
}

/// What the overview shows of the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Shown {
    pub kind: Option<Kind>,
    pub part: Part,
    pub by: GroupBy,
}

/// Counts per part, in the order of [`Part::ALL`].
pub(crate) type Counts = [usize; 4];

/// An entry, whatever its place in the list is by now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    Series(u64),
    Merged(i64),
}

#[derive(Default)]
pub(crate) struct Overview {
    pub open: bool,
    /// the stack on screen was opened in the overview: the way back leads there
    pub behind: bool,
    pub shown: Shown,
    chosen: Option<Entry>,
    /// bring the chosen one into sight
    follow: bool,
    /// tiles beside each other
    columns: usize,
}

/// One line of the middle: the name of a group, or some tiles (places in the list).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Line {
    Head(usize),
    Tiles { from: usize, n: usize },
}

fn lines(items: &[Item], columns: usize) -> Vec<Line> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < items.len() {
        if items[i].is_head() {
            out.push(Line::Head(i));
            i += 1;
            continue;
        }
        let n = items[i..].iter().take(columns).take_while(|x| !x.is_head()).count();
        out.push(Line::Tiles { from: i, n });
        i += n;
    }
    out
}

impl App {
    pub(crate) fn merge_overview_shown(&self) -> bool {
        self.merge_area.overview.open && self.merge_area_active()
    }

    /// Is what the area opened with what the user pointed at?
    pub(crate) fn merge_series_suits(&self, targets: &[i64]) -> bool {
        self.merge_area.series.current().is_some_and(|s| s.merged.is_some_and(|m| targets.contains(&m)) || s.rows.iter().any(|r| targets.contains(&r.image)))
    }

    /// The overview, with the stack or series at hand chosen.
    pub(crate) fn merge_overview_open(&mut self) {
        let at = self.merge_area.series.current().map(|s| match (s.group(), s.merged) {
            (Group::Done, Some(m)) => Entry::Merged(m),
            _ => Entry::Series(s.id),
        });
        let o = &mut self.merge_area.overview;
        (o.open, o.behind, o.follow) = (true, false, true);
        o.chosen = at.or(o.chosen);
    }

    /// The button that leads out of the area was clicked.
    pub(crate) fn merge_back_clicked(&mut self) {
        if self.merge_area.overview.behind {
            return self.merge_overview_open();
        }
        self.switch_area(crate::area_nav::Area::Photos);
    }

    /// For `GRAINEO_MERGE_AREA_TRACE`.
    pub(crate) fn merge_overview_trace(&self) -> String {
        let (f, o) = (&self.merge_area.finder, &self.merge_area.overview);
        format!("overview shown={:?} parts={:?} here/all={:?} entries={} chosen={:?} columns={}", o.shown, f.parts, f.counts, f.items.iter().filter(|i| !i.is_head()).count(), o.chosen, o.columns)
    }

    fn merge_overview_entry(&self, item: &Item) -> Option<Entry> {
        match item {
            Item::Head(..) => None,
            Item::Open(k) => self.merge_area.series.entries.get(*k).map(|s| Entry::Series(s.id)),
            Item::Merged(i) => Some(Entry::Merged(*i)),
        }
    }

    /// Place of the chosen one in the list; the first when it is not there.
    pub(crate) fn merge_overview_at(&self) -> Option<usize> {
        let items = &self.merge_area.finder.items;
        let chosen = self.merge_area.overview.chosen;
        items.iter().position(|i| chosen.is_some() && self.merge_overview_entry(i) == chosen).or_else(|| items.iter().position(|i| !i.is_head()))
    }

    fn merge_overview_choose(&mut self, at: usize) {
        let entry = self.merge_area.finder.items.get(at).and_then(|i| self.merge_overview_entry(i));
        if entry.is_some() {
            (self.merge_area.overview.chosen, self.merge_area.overview.follow) = (entry, true);
        }
    }

    fn merge_overview_go(&mut self, item: &Item) {
        let pick = match item {
            Item::Head(..) => return,
            Item::Open(k) => Pick::Open(*k),
            Item::Merged(i) => Pick::Merged(*i),
        };
        self.merge_finder_picked(pick);
    }

    /// Arrow keys and Return, when no field has them.
    pub(crate) fn merge_overview_keys(&mut self, ctx: &egui::Context) {
        let Some(at) = self.merge_overview_at() else { return };
        let columns = self.merge_area.overview.columns.max(1);
        let none = egui::Modifiers::NONE;
        let pressed = |k| ctx.input_mut(|i| i.consume_key(none, k));
        let lines = lines(&self.merge_area.finder.items, columns);
        let tiles: Vec<(usize, usize)> = lines.iter().filter_map(|l| if let Line::Tiles { from, n } = l { Some((*from, *n)) } else { None }).collect();
        let Some(line) = tiles.iter().position(|(from, n)| (*from..from + n).contains(&at)) else { return };
        let column = at - tiles[line].0;
        let beside = |l: usize, c: usize| tiles[l].0 + c.min(tiles[l].1 - 1);
        let to = if pressed(egui::Key::ArrowRight) {
            if column + 1 < tiles[line].1 { at + 1 } else { beside((line + 1).min(tiles.len() - 1), if line + 1 < tiles.len() { 0 } else { column }) }
        } else if pressed(egui::Key::ArrowLeft) {
            if column > 0 { at - 1 } else if line > 0 { beside(line - 1, usize::MAX) } else { at }
        } else if pressed(egui::Key::ArrowDown) {
            beside((line + 1).min(tiles.len() - 1), column)
        } else if pressed(egui::Key::ArrowUp) {
            beside(line.saturating_sub(1), column)
        } else if pressed(egui::Key::Enter) {
            let item = self.merge_area.finder.items[at].clone();
            return self.merge_overview_go(&item);
        } else {
            return;
        };
        self.merge_overview_choose(to);
    }

    /// The left fach: search, place, kind and part.
    pub(crate) fn merge_overview_left(&mut self, ui: &mut egui::Ui) {
        self.merge_finder_arrange(ui.ctx());
        let mut pick = None;
        let tray = self.merge_back_button(AreaTray::new("merge", "Zusammenfügen", &[])).state(crate::tr("Übersicht"), false);
        let out = tray.top_block().side(Side::Left).show_with(
            ui,
            &mut 0,
            self,
            |ui, app| {
                pick = app.merge_finder_head(ui);
                let counts = app.merge_area.finder.parts;
                let shown = &mut app.merge_area.overview.shown;
                lr::segmented_full(ui, &mut shown.kind, &[(None, "Beide"), (Some(Kind::Hdr), "HDR"), (Some(Kind::Focus), "Fokus")]);
                ui.add_space(8.0);
                for (part, name) in Part::ALL {
                    if part_row(ui, crate::tr(name), counts[part.at()], shown.part == part) {
                        shown.part = part;
                    }
                }
                ui.add_space(6.0);
                let (r, _) = ui.allocate_exact_size(egui::vec2(lr::visible_width(ui), 1.0), egui::Sense::hover());
                ui.painter().hline(r.x_range(), r.center().y, egui::Stroke::new(1.0, lr::RULE()));
                ui.add_space(8.0);
                ui.label(egui::RichText::new(crate::tr("Gruppen")).color(lr::TEXT_DIM()));
                ui.add_space(4.0);
                lr::segmented_full(ui, &mut shown.by, &[(GroupBy::Month, "Monat"), (GroupBy::Folder, "Ordner")]);
            },
            None,
            |_, _, _, _| {},
        );
        if let Some(i) = self.merge_area.finder.take_cursor() {
            self.merge_overview_choose(i);
        }
        if out.back {
            self.merge_back_clicked();
        } else if let Some(p) = pick {
            self.merge_finder_picked(p);
        }
    }

    /// The middle.
    pub(crate) fn merge_overview_middle(&mut self, ui: &mut egui::Ui) {
        let t0 = sysdirs::clock::Instant::now();
        self.merge_finder_arrange(ui.ctx());
        let at = self.merge_overview_at();
        let items = std::mem::take(&mut self.merge_area.finder.items);
        let mut full = ui.available_rect_before_wrap();
        full.max.x -= 4.0;
        if items.is_empty() {
            ui.allocate_rect(full, egui::Sense::hover());
            if !self.lib.merge_search_busy() {
                ui.painter().text(full.center(), egui::Align2::CENTER_CENTER, crate::tr("Keine"), egui::FontId::proportional(lr::UI_SIZE), lr::TEXT_DIM());
            }
            return;
        }
        let width = full.width() - lr::SCROLL_BAND;
        let columns = ((width + GAP) / (CELL_W + GAP)).floor().max(1.0) as usize;
        let cell = ((width - GAP * (columns - 1) as f32) / columns as f32).floor().min(260.0);
        let photo_h = ((cell - 2.0 * PAD) / 1.5).round();
        let tile_h = NAME_H + photo_h + FOOT_H + 2.0;
        let lines = lines(&items, columns);
        let mut tops = Vec::with_capacity(lines.len());
        let mut y = 0.0;
        for l in &lines {
            tops.push(y);
            y += if matches!(l, Line::Head(_)) { HEAD_H } else { tile_h + GAP };
        }
        let o = &mut self.merge_area.overview;
        o.columns = columns;
        let follow = std::mem::take(&mut o.follow);
        let mut missing = Vec::new();
        let (mut chosen, mut open, mut pick) = (None, None, None);
        egui::ScrollArea::vertical().id_salt("merge-overview").auto_shrink([false, false]).show_viewport(ui, |ui, view| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let (whole, _) = ui.allocate_exact_size(egui::vec2(width, y), egui::Sense::hover());
            let place = |line: usize, c: usize| Rect::from_min_size(whole.min + egui::vec2(c as f32 * (cell + GAP), tops[line]), egui::vec2(cell, tile_h));
            if let Some(a) = at.filter(|_| follow) {
                if let Some((l, from)) = lines.iter().enumerate().find_map(|(l, x)| match x { Line::Tiles { from, n } if (*from..from + n).contains(&a) => Some((l, *from)), _ => None }) {
                    let r = place(l, a - from);
                    ui.scroll_to_rect(Rect::from_min_max(r.min - egui::vec2(0.0, HEAD_H), r.max + egui::vec2(0.0, GAP)), None);
                }
            }
            for l in tops.partition_point(|t| *t <= view.top()).saturating_sub(1)..lines.len() {
                if tops[l] > view.bottom() {
                    break;
                }
                let (from, n) = match lines[l] {
                    Line::Head(i) => {
                        let Item::Head(name, n) = &items[i] else { continue };
                        head(ui, Rect::from_min_size(whole.min + egui::vec2(0.0, tops[l]), egui::vec2(width, HEAD_H)), name, *n);
                        continue;
                    }
                    Line::Tiles { from, n } => (from, n),
                };
                for c in 0..n {
                    let (i, r) = (from + c, place(l, c));
                    let id = match &items[i] {
                        Item::Open(k) => ui.scope_id().with(("overview-open", *k)),
                        Item::Merged(m) => ui.scope_id().with(("overview", *m)),
                        Item::Head(..) => continue,
                    };
                    let resp = ui.interact(r, id, egui::Sense::click());
                    if resp.double_clicked() {
                        open = Some(i);
                    } else if resp.clicked() {
                        chosen = Some(i);
                    }
                    if let Item::Merged(m) = items[i] {
                        resp.context_menu(|ui| pick = crate::merge_finder::entry_menu(ui, self, m).or(pick));
                    }
                    self.merge_overview_tile(ui, r, &resp, &items[i], at == Some(i), &mut missing);
                }
            }
            // the name of the group in sight stays on top
            let above = tops.partition_point(|t| *t < view.top());
            let group = |l: usize| if let Line::Head(i) = lines[l] { Some(i) } else { None };
            if let Some((l, i)) = (0..above).rev().find_map(|l| group(l).map(|i| (l, i))) {
                let Item::Head(name, n) = &items[i] else { return };
                let next = (l + 1..lines.len()).find(|l| group(*l).is_some()).map_or(f32::INFINITY, |l| tops[l]);
                let r = Rect::from_min_size(whole.min + egui::vec2(0.0, view.top().min(next - HEAD_H)), egui::vec2(width, HEAD_H));
                ui.painter().rect_filled(r, 0.0, lr::IMAGE_BG());
                head(ui, r, name, *n);
            }
        });
        self.merge_area.finder.items = items;
        self.lib.request_thumbnails(&missing);
        let f = &mut self.merge_area.finder;
        f.cost.note("overview", f.items.len(), t0);
        if let Some(i) = chosen {
            self.merge_overview_choose(i);
            self.merge_area.overview.follow = false;
        }
        if let Some(item) = open.and_then(|i| self.merge_area.finder.items.get(i)).cloned() {
            self.merge_overview_go(&item);
        } else if let Some(p) = pick {
            self.merge_finder_picked(p);
        }
    }

    fn merge_overview_tile(&mut self, ui: &egui::Ui, r: Rect, resp: &egui::Response, item: &Item, current: bool, missing: &mut Vec<i64>) {
        let Some(look) = self.merge_finder_row(item, false) else { return };
        if look.tex.is_none() && look.showable {
            missing.push(look.image);
        }
        let p = ui.painter();
        if current {
            p.rect_filled(r, lr::RADIUS_INNER, lr::TILE_ACTIVE());
            p.rect_stroke(r, lr::RADIUS_INNER, egui::Stroke::new(1.0, lr::TILE_ACTIVE_RING()), egui::StrokeKind::Inside);
        } else if resp.hovered() {
            p.rect_filled(r, lr::RADIUS_INNER, lr::gray(0x1e));
        }
        let (font, small) = (egui::FontId::proportional(lr::UI_SIZE), egui::FontId::proportional(lr::SMALL_SIZE));
        let inner = r.shrink2(egui::vec2(PAD, 0.0));
        let name = crate::merge_finder::tail_ellipsis(p, &look.whole, &font, inner.width());
        if name != look.whole {
            lr::hover_tip(ui, resp, &look.whole);
        }
        p.text(egui::pos2(inner.left(), r.top() + NAME_H / 2.0), egui::Align2::LEFT_CENTER, name, font, if current { lr::TEXT_STRONG() } else { lr::TEXT() });
        let photo = Rect::from_min_max(egui::pos2(inner.left(), r.top() + NAME_H), egui::pos2(inner.right(), r.bottom() - FOOT_H - 2.0));
        crate::bracket::thumb(p, photo, look.tex.as_ref(), true);
        let mark = match look.note {
            Note::Running(_) => format!("{} {}", look.kind.mark(), look.note.text()),
            _ => look.kind.mark().to_string(),
        };
        crate::library_ui::paint_badge(p, photo, &mark, true);
        crate::library_ui::paint_badge(p, photo, &look.count, false);
        if let Note::Running(f) = look.note {
            let line = Rect::from_min_size(egui::pos2(photo.left(), photo.bottom() - 2.0), egui::vec2(photo.width() * f.clamp(0.0, 1.0), 2.0));
            p.rect_filled(line, 0.0, lr::TEXT());
        }
        let y = r.bottom() - FOOT_H / 2.0 - 1.0;
        match look.note {
            Note::Missing | Note::Waiting => {
                p.text(egui::pos2(inner.left(), y), egui::Align2::LEFT_CENTER, look.note.text(), small, look.note.color());
            }
            _ => {
                let folder = self.lib.merge_folder_of(look.image);
                p.text(egui::pos2(inner.left(), y), egui::Align2::LEFT_CENTER, lr::middle_ellipsis_font(p, &folder, &small, inner.width()), small, lr::TEXT_DIM());
            }
        }
    }

    /// The right fach: what is chosen, and the way into it.
    pub(crate) fn merge_overview_right(&mut self, ui: &mut egui::Ui) {
        let item = self.merge_overview_at().and_then(|i| self.merge_area.finder.items.get(i)).cloned();
        let Some((item, look)) = item.and_then(|i| self.merge_finder_row(&i, false).map(|l| (i, l))) else {
            AreaTray::new("merge-right", "Zusammengefügt", &[]).side(Side::Right).show(ui, &mut 0, None, |_, _, _| {});
            return;
        };
        let files: Vec<i64> = match &item {
            Item::Open(k) => self.merge_area.series.entries.get(*k).map(|s| s.rows.iter().map(|r| r.file).collect()).unwrap_or_default(),
            Item::Merged(i) => self.lib.merges.get(*i).map(|m| m.sources.clone()).unwrap_or_default(),
            Item::Head(..) => Vec::new(),
        };
        let state = match (&item, look.note) {
            (_, Note::Missing | Note::Running(_) | Note::Waiting) => look.note.text(),
            (Item::Merged(_), _) => crate::tr("Aktuell").to_string(),
            _ => crate::tr("Nicht zusammengefügt").to_string(),
        };
        let mut facts = vec![("Ordner", self.lib.merge_folder_of(look.image))];
        if let Item::Merged(i) = item {
            let c = self.lib.merge_collections(i);
            if !c.is_empty() {
                facts.push(("Sammlung", c));
            }
        }
        facts.push(("Stand", state));
        let (mut open, mut grid) = (false, false);
        let mut foot = |ui: &mut egui::Ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                grid = lr::secondary_button_min(ui, None, "Im Raster zeigen", 0.0).clicked();
                let w = lr::visible_width(ui);
                open = lr::main_button_min(ui, "Öffnen", look.showable, w).clicked() && look.showable;
            });
        };
        let title = match look.kind { Kind::Hdr => "HDR", Kind::Focus => "Fokus-Stapel" };
        let mut missing = Vec::new();
        AreaTray::new("merge-right", title, &[]).state(look.whole.clone(), false).top_block().side(Side::Right).show_with(
            ui,
            &mut 0,
            self,
            |ui, _| {
                let w = lr::visible_width(ui);
                let (r, _) = ui.allocate_exact_size(egui::vec2(w, (w / 1.5).round()), egui::Sense::hover());
                crate::bracket::thumb(ui.painter(), r, look.tex.as_ref(), true);
            },
            Some(&mut foot),
            |ui, _, parts, app| {
                parts.part(ui, "frames", "Aufnahmen", PartOptions { modified: false, open_at_start: true }, |ui| app.merge_overview_frames(ui, &files, &mut missing));
                parts.part(ui, "facts", "Angaben", PartOptions { modified: false, open_at_start: true }, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (name, value) in &facts {
                        fact(ui, crate::tr(name), value);
                    }
                });
            },
        );
        self.lib.request_thumbnails(&missing);
        if open {
            self.merge_overview_go(&item);
        } else if grid {
            self.merge_show_in_grid(look.image);
        }
    }

    fn merge_overview_frames(&mut self, ui: &mut egui::Ui, files: &[i64], missing: &mut Vec<i64>) {
        let width = lr::visible_width(ui);
        let w = ((width - 4.0 * (COLUMNS - 1) as f32) / COLUMNS as f32).floor();
        let h = (w / 1.5).round();
        let n = files.len().min(FRAMES);
        let (all, _) = ui.allocate_exact_size(egui::vec2(width, n.div_ceil(COLUMNS) as f32 * (h + 4.0)), egui::Sense::hover());
        for (i, f) in files.iter().take(n).enumerate() {
            let r = Rect::from_min_size(all.min + egui::vec2((i % COLUMNS) as f32 * (w + 4.0), (i / COLUMNS) as f32 * (h + 4.0)), egui::vec2(w, h));
            let tex = self.lib.thumbnail_or_note(*f, missing);
            let more = files.len() - n;
            let last = more > 0 && i + 1 == n;
            crate::bracket::thumb(ui.painter(), r, tex.as_ref(), !last);
            if last {
                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, format!("+{}", more + 1), egui::FontId::proportional(lr::UI_SIZE), lr::TEXT_STRONG());
            }
        }
    }
}

fn head(ui: &egui::Ui, r: Rect, name: &str, n: usize) {
    let text = if n > 0 { format!("{name} · {}", crate::dialog::number(n)) } else { name.to_string() };
    let p = ui.painter();
    let g = lr::caps_spaced(p, &text, egui::FontId::proportional(lr::SUBHEAD_SIZE), lr::SUBHEAD_LABEL(), lr::SUBHEAD_SPACING);
    let y = r.bottom() - 8.0 - g.size().y;
    let line = egui::pos2(r.left() + PAD + g.size().x + 10.0, (y + g.size().y / 2.0).round() + 0.5);
    p.galley(egui::pos2(r.left() + PAD, y), g, lr::SUBHEAD_LABEL());
    if line.x < r.right() {
        p.hline(line.x..=r.right(), line.y, egui::Stroke::new(1.0, lr::RULE()));
    }
}

fn part_row(ui: &mut egui::Ui, name: &str, n: usize, on: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(egui::vec2(lr::visible_width(ui), 26.0), egui::Sense::click());
    let p = ui.painter();
    if on || resp.hovered() {
        p.rect_filled(r, lr::RADIUS_INNER, lr::gray(if on { 0x34 } else { 0x22 }));
    }
    let font = egui::FontId::proportional(lr::UI_SIZE);
    p.text(egui::pos2(r.left() + 8.0, r.center().y), egui::Align2::LEFT_CENTER, name, font.clone(), if on { lr::TEXT_STRONG() } else { lr::TEXT() });
    p.text(egui::pos2(r.right() - 8.0, r.center().y), egui::Align2::RIGHT_CENTER, crate::dialog::number(n), font, lr::TEXT_DIM());
    resp.clicked()
}

fn fact(ui: &mut egui::Ui, name: &str, value: &str) {
    let (r, resp) = ui.allocate_exact_size(egui::vec2(lr::visible_width(ui), 24.0), egui::Sense::hover());
    let p = ui.painter();
    let g = lr::caps(p, name, egui::FontId::proportional(lr::SMALL_SIZE), lr::TEXT_DIM());
    p.galley(egui::pos2(r.left(), r.center().y - g.size().y / 2.0), g, lr::TEXT_DIM());
    let left = r.left() + (r.width() * 0.36).round();
    let font = egui::FontId::proportional(lr::UI_SIZE);
    let short = lr::middle_ellipsis_font(p, value, &font, r.right() - left);
    if short != value {
        lr::hover_tip(ui, &resp, value);
    }
    p.text(egui::pos2(left, r.center().y), egui::Align2::LEFT_CENTER, short, font, lr::TEXT());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_group_starts_a_line_of_its_own() {
        let items = [Item::Head("a".into(), 0), Item::Open(0), Item::Head("b".into(), 5), Item::Merged(1), Item::Merged(2), Item::Merged(3), Item::Merged(4), Item::Merged(5)];
        assert_eq!(lines(&items, 4), [Line::Head(0), Line::Tiles { from: 1, n: 1 }, Line::Head(2), Line::Tiles { from: 3, n: 4 }, Line::Tiles { from: 7, n: 1 }]);
        assert!(lines(&[], 4).is_empty());
    }
}
