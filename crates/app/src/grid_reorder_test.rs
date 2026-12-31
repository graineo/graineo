//! Test aids of the own sequence in the grid (`grid_reorder.rs`), only with `GRAINEO_DATA_DIR`.
//!
//! `GRAINEO_REORDER_TEST="select=3,4@3;drag=before:14@4;drop@6;key=cmd+Right@7;key=cmd+shift+Left@8;undo@9;menu=5@10"`:
//! per entry the second it happens after the grid shows photos. Places are numbers of the tiles as shown (1-based).
//! `select` chooses tiles, `drag=before:N` holds a drag with the selection (or the active photo) in front of tile N
//! (`before:end` = behind the last, `before:Ne` = at the right end of the row before tile N, so at a chapter boundary
//! the end of the chapter before; the line stands for screenshots), `drop` lets it go, `key` does what the key does
//! (`cmd+Left`, `cmd+Right`, `cmd+Up`, `cmd+Down`, with `shift` the start/end of Left/Right; `cmd+X` takes the selection
//! up, `cmd+V` puts it down in front of the active photo), `undo` presses ⌘Z, `menu=N` draws the photo menu of tile N
//! open with the submenu "Ordnen" beside it (`menu=N:chapters`: with its submenu "In Kapitel" beside that), `into=K`
//! sends the selection (or the active photo) to chapter K as that submenu does. Chapters and "Beiseite": `chapter=N` begins a chapter in front of tile N,
//! `title=K:Text` names chapter K (1-based), `dissolve=K` dissolves it, `aside=N,M` sets tiles aside, `back=N,M` puts
//! them back, `headmenu=K` draws the menu of chapter K's heading, `asorder` opens "Als Sammlung ordnen …", `band` shows
//! the story band (`band=1@s`), `reverse` turns the arrow of the sort order round (places are then those of the view
//! turned round). The fach ORDNEN (`grid_order_tray.rs`): `chmove=K:J` moves chapter K in front of chapter J (`J=end`:
//! behind the last), `chjump=K` scrolls the grid to chapter K, `asideback` puts every photo set aside back,
//! `asiderejected` sets the rejected photos aside; the fach itself opens with `GRAINEO_TOOL_SIDES="library;right=order"`.
//!
//! Every change of the sequence writes `reorder: <collection> |1 Title| a,b,c |2| d,e [aside] f` (the first 40 names in
//! the order of the collection, the lead without a mark) to stderr. `GRAINEO_REORDER_TRACE=1` writes
//! `reorder-grid @x,y,w,h` (the grid on screen), `reorder-tile <n> @x,y` (centre of each tile in view) and
//! `reorder-head <k> @x,y` (each heading in view) and `reorder-band @x,y,w,h` (the story band) whenever the layout changes, for real drags with `GRAINEO_INPUT`
//! (`press`, `move`, `release`).
//!
//! Inside an open series `drag`, `drop` and `key` order the series, in every view (`library_series_order.rs`); each
//! open series is written as `series-order: <stack>[ ordered] from tile <n>: 1/3 a.jpg* 2/3 …` (`*`: the cover) when
//! one changed.

use super::*;
use grid_reorder::Move;

#[derive(Clone, Debug, PartialEq)]
enum Ev {
    Select(Vec<usize>),
    /// in front of this list position (`usize::MAX` = at the end), at the right end of the row before it
    Drag(usize, bool),
    Drop,
    Key(Move),
    /// ⌘X / ⌘V
    Lift,
    Put,
    Undo,
    /// the tile, and whether the submenu "In Kapitel" is drawn too
    Menu(usize, bool),
    /// "In Kapitel" K for the selection (the active photo)
    Into(usize),
    /// a chapter in front of this tile
    Chapter(usize),
    /// name chapter K
    Title(usize, String),
    Dissolve(usize),
    /// set tiles aside (`true`) / put them back
    Aside(Vec<usize>, bool),
    /// the menu of chapter K's heading
    HeadMenu(usize),
    /// "Als Sammlung ordnen …"
    ArrangeAsk,
    /// the story band on
    Band,
    /// the arrow of the sort order turned round (as a click on it)
    Reverse,
    /// the fach ORDNEN: chapter K in front of chapter J (`usize::MAX`: to the end), jump to chapter K, all photos back,
    /// the rejected ones aside
    ChapterMove(usize, usize),
    ChapterJump(usize),
    AsideBack,
    AsideRejected,
}

#[derive(Default)]
pub(super) struct Hook {
    loaded: bool,
    start: Option<sysdirs::clock::Instant>,
    events: Vec<(f64, Ev)>,
    held: Option<(usize, bool)>,
    menu: Option<usize>,
    menu_chapters: bool,
    head_menu: Option<usize>,
    /// where each heading stands (group index, screen position), as last traced
    heads: Vec<(usize, i32, i32)>,
    trace_tiles: bool,
    trace_names: bool,
    layout: Option<(u64, usize, i32, [i32; 4], i32)>,
    names_gen: u64,
    series_gen: u64,
    series_lines: Vec<String>,
}

fn parse(spec: &str) -> Vec<(f64, Ev)> {
    let mut v: Vec<(f64, Ev)> = spec
        .split(';')
        .filter_map(|item| {
            let (what, at) = item.trim().rsplit_once('@')?;
            let at: f64 = at.trim().parse().ok()?;
            let (name, value) = what.split_once('=').unwrap_or((what, ""));
            let ev = match name.trim() {
                "select" => Ev::Select(value.split(',').filter_map(|x| x.trim().parse().ok()).collect()),
                "drag" => {
                    let n = value.strip_prefix("before:")?;
                    let (n, end) = match n.strip_suffix('e') {
                        Some(x) if !x.is_empty() && x.chars().all(|c| c.is_ascii_digit()) => (x, true),
                        _ => (n, false),
                    };
                    Ev::Drag(if n == "end" { usize::MAX } else { n.parse::<usize>().ok()?.checked_sub(1)? }, end)
                }
                "chapter" => Ev::Chapter(value.parse::<usize>().ok()?.checked_sub(1)?),
                "title" => {
                    let (k, text) = value.split_once(':')?;
                    Ev::Title(k.parse().ok()?, text.to_string())
                }
                "dissolve" => Ev::Dissolve(value.parse().ok()?),
                "aside" | "back" => Ev::Aside(value.split(',').filter_map(|x| x.trim().parse::<usize>().ok()?.checked_sub(1)).collect(), name.trim() == "aside"),
                "headmenu" => Ev::HeadMenu(value.parse().ok()?),
                "asorder" => Ev::ArrangeAsk,
                "band" => Ev::Band,
                "reverse" => Ev::Reverse,
                "chmove" => {
                    let (k, j) = value.split_once(':')?;
                    Ev::ChapterMove(k.parse().ok()?, if j == "end" { usize::MAX } else { j.parse().ok()? })
                }
                "chjump" => Ev::ChapterJump(value.parse().ok()?),
                "asideback" => Ev::AsideBack,
                "asiderejected" => Ev::AsideRejected,
                "drop" => Ev::Drop,
                "key" => {
                    let shift = value.contains("shift");
                    match value.rsplit('+').next()? {
                        "Left" => Ev::Key(if shift { Move::First } else { Move::Earlier }),
                        "Right" => Ev::Key(if shift { Move::Last } else { Move::Later }),
                        "Up" => Ev::Key(Move::RowUp),
                        "Down" => Ev::Key(Move::RowDown),
                        "X" => Ev::Lift,
                        "V" => Ev::Put,
                        _ => return None,
                    }
                }
                "undo" => Ev::Undo,
                "menu" => {
                    let (n, chapters) = match value.strip_suffix(":chapters") {
                        Some(n) => (n, true),
                        None => (value, false),
                    };
                    Ev::Menu(n.parse::<usize>().ok()?.checked_sub(1)?, chapters)
                }
                "into" => Ev::Into(value.parse().ok()?),
                _ => return None,
            };
            Some((at, ev))
        })
        .collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v
}

impl Hook {
    fn load(&mut self) {
        if std::mem::replace(&mut self.loaded, true) || engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
            return;
        }
        let spec = engine::env::var("GRAINEO_REORDER_TEST").ok();
        self.events = spec.as_deref().map(parse).unwrap_or_default();
        self.trace_tiles = engine::env::var("GRAINEO_REORDER_TRACE").is_ok_and(|v| v == "1");
        self.trace_names = self.trace_tiles || spec.is_some();
    }

    /// The place a held drag stands in front of (list position; `usize::MAX` = at the end).
    pub(super) fn held_slot(&self) -> Option<(usize, bool)> {
        self.held
    }
}

impl LibraryView {
    /// Runs the entries that are due.
    pub(super) fn reorder_hook_frame(&mut self, ui: &egui::Ui, geo: &crate::library_select::GridGeometry) {
        self.reorder.hook.load();
        if self.reorder.hook.events.is_empty() && self.reorder.hook.held.is_none() && self.reorder.hook.menu.is_none() && self.reorder.hook.head_menu.is_none() {
            return;
        }
        if self.visible.is_empty() || self.refilter {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        let ctx = ui.ctx().clone();
        let now = self.reorder.hook.start.get_or_insert_with(sysdirs::clock::Instant::now).elapsed().as_secs_f64();
        while self.reorder.hook.events.first().is_some_and(|e| e.0 <= now) {
            let (_, ev) = self.reorder.hook.events.remove(0);
            self.reorder_hook_run(&ctx, ev, geo);
        }
        if self.reorder.hook.held.is_some() {
            // the drag is held like a pressed pointer: the payload stays
            let images: Vec<i64> = {
                let sel = self.selected_ids();
                self.shown_images().into_iter().filter(|b| sel.contains(b)).collect()
            };
            if let Some(&first) = images.first() {
                let file = self.index.get(&first).map_or(0, |&i| self.rows[i].file);
                egui::DragAndDrop::set_payload(&ctx, PhotoDrag { images, file });
            }
        }
        if let Some(n) = self.reorder.hook.menu {
            self.reorder_test_menu(ui, n);
        }
        if let Some(k) = self.reorder.hook.head_menu {
            self.reorder_test_head_menu(ui, k);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    fn reorder_hook_run(&mut self, ctx: &egui::Context, ev: Ev, geo: &crate::library_select::GridGeometry) {
        let at = |b: &Self, n: usize| b.visible.get(n).and_then(|&i| b.rows.get(i)).map(|z| z.image);
        engine::log(&format!("reorder test: {ev:?}"));
        match ev {
            Ev::Select(places) => {
                let images: Vec<i64> = places.iter().filter_map(|&p| at(self, p.checked_sub(1)?)).collect();
                if let Some(&first) = images.first() {
                    self.selection = images.iter().copied().collect();
                    self.active = Some(first);
                    self.nothing_selected = false;
                    self.sel_ext = None;
                }
            }
            Ev::Drag(n, end) => self.reorder.hook.held = Some((n.min(geo.rows.total()), end)),
            Ev::Drop => {
                let Some((slot, end)) = self.reorder.hook.held.take() else { return };
                egui::DragAndDrop::clear_payload(ctx);
                let shown = self.shown_images();
                let sel = self.selected_ids();
                let block: HashSet<i64> = shown.iter().copied().filter(|b| sel.contains(b)).collect();
                let series = self.series_ordering(&block).and_then(|s| super::grid_reorder::slot_before_at(geo, slot, end).and_then(|slot| self.series_place(&s, geo, slot, None)).map(|p| (s, p)));
                if let Some((s, place)) = series {
                    self.series_order_commit(&s, &block, place);
                } else if self.reorder_writable() {
                    let display = self.display_groups(&shown);
                    let at_end = end && slot > 0 && slot < geo.rows.total();
                    if !self.sequence_settled() || !super::grid_sequence::place_is_noop(&display, &block, slot, at_end) {
                        self.reorder_commit(&shown, &block, slot, at_end);
                    }
                }
            }
            Ev::Key(m) => self.reorder_step(m),
            Ev::Lift => self.lift_selection(),
            Ev::Chapter(n) => {
                if let Some(image) = at(self, n) {
                    self.begin_chapter_before(image, false);
                }
            }
            Ev::Title(k, text) => {
                if let Some(id) = self.chapter_id(k) {
                    // as typed into the title field when it is open for this chapter (then part of its ⌘Z step)
                    let open = self.reorder.chapter_edit.take_if(|e| e.id == id);
                    self.rename_chapter(id, text, open.and_then(|e| e.joins));
                }
            }
            Ev::Dissolve(k) => {
                if let Some(id) = self.chapter_id(k) {
                    self.dissolve_chapter(id);
                }
            }
            Ev::Aside(places, aside) => {
                let tiles: HashSet<i64> = places.iter().filter_map(|&p| at(self, p)).collect();
                self.set_aside_tiles(&tiles, aside);
            }
            Ev::HeadMenu(k) => self.reorder.hook.head_menu = Some(k),
            Ev::ArrangeAsk => self.ask_new_collection_from_view(),
            Ev::Band => self.story_band = true,
            Ev::Reverse => self.toggle_sort_reversed(),
            Ev::ChapterMove(k, j) => {
                if let Some(id) = self.chapter_id(k) {
                    let before = if j == usize::MAX { None } else { self.chapter_id(j) };
                    self.move_chapter(id, before);
                }
            }
            Ev::ChapterJump(k) => {
                if let Some(id) = self.chapter_id(k) {
                    self.jump_to_chapter(id);
                }
            }
            Ev::AsideBack => {
                let all = self.aside_tiles();
                self.set_aside_images(all, false);
            }
            Ev::AsideRejected => {
                let rejected = self.rejected_images();
                self.set_aside_images(rejected, true);
            }
            Ev::Put => {
                if let Some(active) = self.active {
                    self.drop_before(active);
                }
            }
            Ev::Undo => {
                if !self.undo_waits() {
                    self.manage_undo();
                }
            }
            Ev::Into(k) => {
                if let (Some(active), Some(id)) = (self.active, self.chapter_id(k)) {
                    self.send_to_chapter(active, id);
                }
            }
            Ev::Menu(n, chapters) => {
                if let Some(image) = at(self, n) {
                    self.selection.clear();
                    self.active = Some(image);
                    self.nothing_selected = false;
                    self.reorder.hook.menu = Some(n);
                    self.reorder.hook.menu_chapters = chapters;
                    TEST_PHOTO_MENU.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    /// ID of chapter K (1-based, in the order of the collection).
    fn chapter_id(&self, k: usize) -> Option<i64> {
        self.sequence()?.state.chapters.get(k.checked_sub(1)?).map(|c| c.id)
    }

    /// The menu of a chapter heading, drawn beside the heading (a context menu cannot be opened without the mouse).
    fn reorder_test_head_menu(&self, ui: &egui::Ui, k: usize) {
        let Some(group) = self.jump_bar.groups(self.visible_gen).and_then(|gs| gs.iter().position(|g| matches!(g.key, crate::grid_groups::GroupKey::Chapter { number, .. } if number as usize == k))) else { return };
        let Some(&(_, x, y)) = self.reorder.hook.heads.iter().find(|h| h.0 == group) else { return };
        egui::Area::new(egui::Id::new("test-head-menu")).order(egui::Order::Foreground).fixed_pos(egui::pos2(x as f32, y as f32 + 10.0)).show(ui.ctx(), |ui| {
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                ui.set_width(160.0);
                let _ = lr::menu_item(ui, crate::tr("Umbenennen"), "", true);
                let _ = lr::menu_item(ui, crate::tr("Kapitel auflösen"), "", true);
            });
        });
    }

    /// Heading `group` stands at `at` (screen): remembered for the test menu, written with `GRAINEO_REORDER_TRACE=1`.
    pub(super) fn reorder_trace_heading(&mut self, group: usize, key: &crate::grid_groups::GroupKey, at: egui::Pos2) {
        if !self.reorder.hook.loaded {
            self.reorder.hook.load();
        }
        let (x, y) = (at.x.round() as i32, at.y.round() as i32);
        if let Some(h) = self.reorder.hook.heads.iter_mut().find(|h| h.0 == group) {
            if (h.1, h.2) == (x, y) {
                return;
            }
            (h.1, h.2) = (x, y);
        } else {
            self.reorder.hook.heads.push((group, x, y));
        }
        if self.reorder.hook.trace_tiles {
            let k = match key {
                crate::grid_groups::GroupKey::Chapter { number, .. } => *number as usize,
                _ => group,
            };
            eprintln!("reorder-head {k} @{x},{y}");
        }
    }

    /// The photo menu is drawn by `test_photo_menu`; the submenu "Ordnen" stands beside it.
    fn reorder_test_menu(&self, ui: &egui::Ui, n: usize) {
        let Some(image) = self.visible.get(n).and_then(|&i| self.rows.get(i)).map(|z| z.image) else { return };
        let menu = self.reorder_menu(image).unwrap_or(super::grid_reorder::OrderMenu::Open(Default::default(), Vec::new()));
        let at = ui.max_rect().left_top() + egui::vec2(160.0 + 306.0, 120.0 + 583.0);
        egui::Area::new(egui::Id::new("test-reorder-menu")).order(egui::Order::Foreground).fixed_pos(at).show(ui.ctx(), |ui| {
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                ui.set_width(200.0);
                // the entries of the real submenu (never acted on here)
                let _ = match &menu {
                    super::grid_reorder::OrderMenu::Open(state, chapters) => super::grid_reorder::order_entries(ui, *state, chapters),
                    super::grid_reorder::OrderMenu::SortBlocked => lr::locked(ui, Some(crate::grid_order_menu::sort_reason()), |ui| super::grid_reorder::order_entries(ui, Default::default(), &[])),
                };
            });
        });
        let super::grid_reorder::OrderMenu::Open(_, chapters) = &menu else { return };
        if !self.reorder.hook.menu_chapters || chapters.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::new("test-reorder-chapters")).order(egui::Order::Foreground).fixed_pos(at + egui::vec2(214.0, 200.0)).show(ui.ctx(), |ui| {
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                let _ = super::grid_reorder::chapter_entries(ui, chapters);
            });
        });
    }

    /// Writes the order of the collection (and the layout for real drags) to stderr when it changed.
    pub(super) fn reorder_trace(&mut self, ui: &egui::Ui, view: egui::Rect, geo: &crate::library_select::GridGeometry) {
        if !self.reorder.hook.loaded {
            self.reorder.hook.load();
        }
        if self.reorder.hook.trace_names && self.reorder.hook.names_gen != self.visible_gen && !self.refilter && self.sort_shown() == SortOrder::Own {
            self.reorder.hook.names_gen = self.visible_gen;
            if let Some(seq) = self.sequence() {
                let name = |b: &i64| self.index.get(b).map(|&i| self.rows[i].name.clone());
                let mut line = format!("reorder: {}", seq.collection);
                let mut n = 0;
                let mut chapter = 0;
                for (group, images) in seq.state.groups() {
                    match group {
                        library::collection_sequence::Group::Lead => {}
                        library::collection_sequence::Group::Chapter(id) => {
                            chapter += 1;
                            let title = seq.state.chapters.iter().find(|c| c.id == id).map(|c| c.title.as_str()).unwrap_or("");
                            line.push_str(&if title.is_empty() { format!(" |{chapter}|") } else { format!(" |{chapter} {title}|") });
                        }
                        library::collection_sequence::Group::Aside => line.push_str(" [aside]"),
                    }
                    let names: Vec<String> = images.iter().filter_map(name).take(40usize.saturating_sub(n)).collect();
                    n += names.len();
                    if !names.is_empty() {
                        line.push(' ');
                        line.push_str(&names.join(","));
                    }
                }
                eprintln!("{line}");
            }
        }
        if self.reorder.hook.trace_names && self.reorder.hook.series_gen != self.visible_gen && !self.refilter {
            self.reorder.hook.series_gen = self.visible_gen;
            let mut lines = Vec::new();
            for (n, &i) in self.visible.iter().enumerate() {
                let z = &self.rows[i];
                let Some(m) = self.series.marks.get(&z.image).filter(|m| !m.collapsed) else { continue };
                let s = &self.series.stacks[m.stack];
                if m.first {
                    lines.push(format!("series-order: {}{} from tile {}:", s.id, if s.ordered { " ordered" } else { "" }, n + 1));
                }
                if let Some(l) = lines.last_mut() {
                    l.push_str(&format!(" {}/{} {}{}", m.pos, m.shown, z.name, if s.top() == z.image { "*" } else { "" }));
                }
            }
            if lines != self.reorder.hook.series_lines {
                lines.iter().for_each(|l| eprintln!("{l}"));
                self.reorder.hook.series_lines = lines;
            }
        }
        if !self.reorder.hook.trace_tiles {
            return;
        }
        let key = (self.visible_gen, geo.columns, geo.cell as i32, [view.left() as i32, view.top() as i32, view.width() as i32, view.height() as i32], self.grid_y.round() as i32);
        if self.reorder.hook.layout == Some(key) {
            return;
        }
        self.reorder.hook.layout = Some(key);
        eprintln!("reorder-grid @{:.0},{:.0},{:.0},{:.0}", view.left(), view.top(), view.width(), view.height());
        if let Some(b) = self.story.last {
            eprintln!("reorder-band @{:.0},{:.0},{:.0},{:.0}", b.left(), b.top(), b.width(), b.height());
        }
        let (rows, total) = (geo.rows.len(), geo.rows.total());
        for row in 0..rows {
            let Some((first, count)) = geo.rows.photos(row) else { continue };
            let top = view.top() + geo.rows.top(row) - self.grid_y;
            if top + geo.cell_h < view.top() || top > view.bottom() {
                continue;
            }
            for c in 0..count.min(total) {
                let (x, y) = (view.left() + (c as f32 + 0.5) * geo.cell, top + geo.cell_h / 2.0);
                eprintln!("reorder-tile {} @{:.0},{:.0}", first + c + 1, x, y);
            }
        }
        let _ = ui;
    }
}
