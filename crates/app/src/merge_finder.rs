//! The list of the merge area: what is open, then every merged photo of the library by month, with a search and the
//! choice between the place the user came from and the whole library. It only finds; putting in order is the library's.
//! The rows are laid out once per change ([`Finder::arrange`]), drawn are only those in sight; nothing here reads the
//! database. What is open belongs to `merge_series.rs`, the merged photos to `library_merges.rs`.

use std::collections::HashSet;
use std::hash::{Hash as _, Hasher as _};

use eframe::egui;
use egui::Rect;

use crate::library_ui::library_merges::{Merge, Merges};
use crate::merge_kind::Kind;
use crate::merge_overview::{Counts, GroupBy, Part, Shown};
use crate::merge_series::{Group, Series, Stand};
use crate::{lr, App};

const ROW_H: f32 = 44.0;
/// The name of a group.
const GROUP_H: f32 = 24.0;
/// More scrolls: five rows and two groups.
const MAX_H: f32 = 268.0;
/// From here on the list is long: what was opened last stands on top, the months say how many they hold.
const MANY: usize = 20;
const RECENT: usize = 3;
const PICTURE: egui::Vec2 = egui::vec2(54.0, 36.0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Scope {
    /// the folder, collection … the area was entered from
    #[default]
    Here,
    All,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Item {
    /// name of a group, how many it holds (0: not said)
    Head(String, usize),
    /// entry of `merge_series.rs`
    Open(usize),
    /// merged photo (image)
    Merged(i64),
}

impl Item {
    pub fn is_head(&self) -> bool {
        matches!(self, Item::Head(..))
    }
}

/// What the list is laid out from.
struct Facts<'a> {
    merges: &'a Merges,
    open: Vec<(Group, usize, &'a str)>,
    /// merged photos that still have their row among the open ones
    busy: HashSet<i64>,
    hits: Option<&'a HashSet<i64>>,
    /// laid out for the overview (`merge_overview.rs`): what it shows, the kinds of the open ones, names of the folders
    wide: Option<Wide<'a>>,
}

struct Wide<'a> {
    shown: Shown,
    kinds: Vec<Kind>,
    folder: &'a dyn Fn(i64) -> String,
}

#[derive(Default)]
pub(crate) struct Finder {
    pub text: String,
    pub scope: Scope,
    /// name and merged photos of the place the user came from (`None`: the whole library)
    pub here: Option<(String, HashSet<i64>)>,
    /// opened last, newest first
    recent: Vec<i64>,
    /// those of them the list shows on top: as it was on entering, so that no row moves under the pointer
    recent_shown: Vec<i64>,
    pub items: Vec<Item>,
    /// how many the place and the library hold of what is searched for
    pub counts: (usize, usize),
    /// how many the parts of the overview hold
    pub parts: Counts,
    key: u64,
    /// the row the arrow keys are on
    cursor: Option<usize>,
    /// bring the row at hand (or the one of the arrow keys) into sight
    follow: bool,
    /// put the cursor into the search field
    pub focus: bool,
    height: f32,
    /// the pointer is over the rows
    pub pointed: bool,
    /// time spent drawing (test aid)
    pub cost: Cost,
}

/// For `GRAINEO_MERGE_AREA_TRACE`: what drawing the list or the overview costs, said every 60 frames.
#[derive(Default)]
pub(crate) struct Cost {
    n: u32,
    sum: f32,
    most: f32,
}

impl Cost {
    pub fn note(&mut self, what: &str, entries: usize, since: sysdirs::clock::Instant) {
        if !crate::merge_area::tracing() {
            return;
        }
        let ms = since.elapsed().as_secs_f32() * 1000.0;
        (self.n, self.sum, self.most) = (self.n + 1, self.sum + ms, self.most.max(ms));
        if self.n == 60 {
            eprintln!("merge-area: {what} of {entries} rows drawn in {:.2} ms, at most {:.2} ms", self.sum / 60.0, self.most);
            *self = Cost::default();
        }
    }
}

impl Finder {
    /// The area opens.
    pub fn enter(&mut self, here: Option<(String, HashSet<i64>)>) {
        self.scope = if here.as_ref().is_some_and(|h| !h.1.is_empty()) { Scope::Here } else { Scope::All };
        self.here = here;
        self.text.clear();
        self.recent_shown = self.recent.clone();
        (self.key, self.cursor, self.follow, self.height, self.pointed) = (0, None, true, 0.0, false);
    }

    pub fn opened(&mut self, image: i64) {
        self.recent.retain(|i| *i != image);
        self.recent.insert(0, image);
        self.recent.truncate(RECENT);
        self.follow = true;
    }

    pub fn searching(&self) -> bool {
        !self.text.trim().is_empty()
    }

    fn arrange(&mut self, f: &Facts, key: u64) {
        if self.key == key && key != 0 {
            return;
        }
        self.key = key;
        let words: Vec<String> = self.text.to_lowercase().split_whitespace().map(str::to_string).collect();
        let mut merged: Vec<&Merge> = f.merges.all().iter().filter(|m| !f.busy.contains(&m.image) && f.hits.is_none_or(|h| h.contains(&m.image))).collect();
        let of_here = |m: &Merge| self.here.as_ref().is_none_or(|h| h.1.contains(&m.image));
        self.counts = (merged.iter().filter(|m| of_here(m)).count(), merged.len());
        if self.scope == Scope::Here {
            merged.retain(|m| of_here(m));
        }
        merged.sort_by(|a, b| b.capture.cmp(&a.capture).then(b.file.cmp(&a.file)));
        let mut items = Vec::new();
        let mut open: Vec<(Group, usize, &str)> = f.open.iter().filter(|(_, _, name)| words.iter().all(|w| name.to_lowercase().contains(w.as_str()))).copied().collect();
        if let Some(w) = &f.wide {
            let kind = |k: Kind| w.shown.kind.is_none_or(|x| x == k);
            open.retain(|o| w.kinds.get(o.1).is_some_and(|k| kind(*k)));
            merged.retain(|m| kind(m.kind));
            let of = |p: Part| open.iter().filter(|o| p.holds(o.0)).count();
            self.parts = [open.len() + merged.len(), of(Part::Open), of(Part::Found), merged.len()];
            open.retain(|o| w.shown.part.holds(o.0));
            if !w.shown.part.holds(Group::Done) {
                merged.clear();
            }
        }
        for g in Group::OPEN {
            let of: Vec<usize> = open.iter().filter(|(group, ..)| *group == g).map(|o| o.1).collect();
            if !of.is_empty() {
                items.push(Item::Head(crate::tr(g.title()).to_string(), 0));
                items.extend(of.into_iter().map(Item::Open));
            }
        }
        let many = merged.len() >= MANY;
        let count = |n: usize| if many || f.wide.is_some() || self.searching() { n } else { 0 };
        let recent: Vec<i64> = if many && f.wide.is_none() && !self.searching() { self.recent_shown.iter().copied().filter(|i| merged.iter().any(|m| m.image == *i)).collect() } else { Vec::new() };
        if !recent.is_empty() {
            items.push(Item::Head(crate::tr("Zuletzt geöffnet").to_string(), 0));
            items.extend(recent.iter().map(|i| Item::Merged(*i)));
            merged.retain(|m| !recent.contains(&m.image));
        }
        match f.wide.as_ref().filter(|w| w.shown.by == GroupBy::Folder) {
            Some(w) => {
                let mut folders: Vec<(String, i64)> = merged.iter().map(|m| m.folder).collect::<HashSet<_>>().into_iter().map(|o| ((w.folder)(o), o)).collect();
                folders.sort();
                for (name, folder) in folders {
                    let of: Vec<Item> = merged.iter().filter(|m| m.folder == folder).map(|m| Item::Merged(m.image)).collect();
                    items.push(Item::Head(name, count(of.len())));
                    items.extend(of);
                }
            }
            None => {
                for of in merged.chunk_by(|a, b| month(a) == month(b)) {
                    items.push(Item::Head(month_title(month(of[0])), count(of.len())));
                    items.extend(of.iter().map(|m| Item::Merged(m.image)));
                }
            }
        }
        self.items = items;
        self.cursor = None;
        // (as high as the whole list needs, whatever is chosen or searched for: nothing below it moves)
        let rows = f.open.len() + f.merges.all().len();
        let groups = f.merges.all().iter().map(month).collect::<HashSet<_>>().len() + f.open.iter().map(|o| o.0).collect::<HashSet<_>>().len();
        self.height = self.height.max((rows as f32 * ROW_H + groups as f32 * GROUP_H).clamp(ROW_H, MAX_H));
    }

    /// The row the arrow keys of the search field went to, once.
    pub fn take_cursor(&mut self) -> Option<usize> {
        self.cursor.take()
    }

    /// The next row up or down from the one the arrow keys are on, else from the one at hand.
    fn step(&mut self, at: Option<usize>, down: bool) {
        let rows: Vec<usize> = (0..self.items.len()).filter(|i| !self.items[*i].is_head()).collect();
        let now = self.cursor.or(at).and_then(|i| rows.iter().position(|r| *r == i));
        let to = match now {
            Some(p) if down => (p + 1).min(rows.len().saturating_sub(1)),
            Some(p) => p.saturating_sub(1),
            None => 0,
        };
        self.cursor = rows.get(to).copied();
        self.follow = true;
    }
}

/// "2026-10"
fn month(m: &Merge) -> &str {
    m.capture.as_deref().and_then(|c| c.get(..7)).unwrap_or("")
}

pub(crate) fn month_title(key: &str) -> String {
    if key.is_empty() {
        return crate::tr("Ohne Datum").to_string();
    }
    format!("{} {}", crate::library_ui::month_name(key), &key[..4])
}

/// What a click in the list asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Pick {
    Open(usize),
    Merged(i64),
    TakeOut(usize),
    InGrid(i64),
    Collection(i64, i64),
    Overview,
}

impl App {
    /// Lay the list out again when anything it is made of changed.
    pub(crate) fn merge_finder_arrange(&mut self, ctx: &egui::Context) {
        let text = self.merge_area.finder.text.clone();
        let hits = self.lib.merge_hits(ctx, &text).cloned();
        let open: Vec<(Group, usize, &str)> = self.merge_area.series.entries.iter().enumerate().filter(|(_, s)| s.group() != Group::Done).map(|(k, s)| (s.group(), k, s.name.as_str())).collect();
        let busy: HashSet<i64> = self.merge_area.series.entries.iter().filter(|s| s.group() != Group::Done).filter_map(|s| s.merged).collect();
        let mut h = std::hash::DefaultHasher::new();
        let shown = self.merge_area.overview.open.then_some(self.merge_area.overview.shown);
        let kinds: Vec<Kind> = self.merge_area.series.entries.iter().map(|s| s.kind).collect();
        (self.lib.merges.version, self.lib.merge_search_stamp(), &text, self.merge_area.finder.scope, &open, busy.len(), shown, &kinds).hash(&mut h);
        let folder = |o: i64| self.lib.merge_folder(o);
        let facts = Facts { merges: &self.lib.merges, open, busy, hits: hits.as_ref(), wide: shown.map(|shown| Wide { shown, kinds, folder: &folder }) };
        self.merge_area.finder.arrange(&facts, h.finish().max(1));
    }

    /// The search and the choice of the place, above the list and above the overview.
    pub(crate) fn merge_finder_head(&mut self, ui: &mut egui::Ui) -> Option<Pick> {
        let id = ui.scope_id().with(("lr-search", "merge-find"));
        let f = &mut self.merge_area.finder;
        if std::mem::take(&mut f.focus) {
            ui.memory_mut(|m| m.request_focus(id));
        }
        let mut pick = None;
        let focused = ui.memory(|m| m.has_focus(id));
        if focused {
            let none = egui::Modifiers::NONE;
            let at = self.merge_finder_at();
            let f = &mut self.merge_area.finder;
            for (key, down) in [(egui::Key::ArrowDown, true), (egui::Key::ArrowUp, false)] {
                if ui.input_mut(|i| i.consume_key(none, key)) {
                    f.step(at, down);
                }
            }
        }
        let width = lr::visible_width(ui);
        let f = &mut self.merge_area.finder;
        let r = lr::search_field_h(ui, &mut f.text, "merge-find", crate::tr("Suchen"), width, 24.0);
        lr::tip_key(ui, &r, "Name, Ordner oder Stichwort", "search");
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) && !f.text.is_empty() {
            f.text.clear();
            ui.memory_mut(|m| m.request_focus(id));
        } else if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            let first = || f.items.iter().position(|i| !i.is_head());
            pick = match f.cursor.or_else(first).and_then(|i| f.items.get(i)) {
                Some(Item::Open(k)) => Some(Pick::Open(*k)),
                Some(Item::Merged(i)) => Some(Pick::Merged(*i)),
                _ => None,
            };
        }
        ui.add_space(6.0);
        let (here, all) = f.counts;
        if let Some((name, _)) = &f.here {
            // (each half as wide as the other, the number always whole)
            let font = egui::FontId::proportional(lr::UI_SIZE);
            let number = format!(" {}", crate::dialog::number(here));
            let end = ui.painter().layout_no_wrap(number.clone(), font.clone(), lr::TEXT()).size().x;
            let left = format!("{}{number}", lr::middle_ellipsis_font(ui.painter(), name, &font, width / 2.0 - 20.0 - end));
            let right = format!("{} {}", crate::tr("Alle"), crate::dialog::number(all));
            if lr::segmented_full(ui, &mut f.scope, &[(Scope::Here, left.as_str()), (Scope::All, right.as_str())]) {
                f.follow = true;
            }
            ui.add_space(6.0);
        }
        pick
    }

    /// Place of the entry at hand in the list.
    fn merge_finder_at(&self) -> Option<usize> {
        if self.merge_area.overview.open {
            return self.merge_overview_at();
        }
        let l = &self.merge_area.series;
        let merged = l.current().filter(|s| s.group() == Group::Done).and_then(|s| s.merged);
        self.merge_area.finder.items.iter().position(|i| match i {
            Item::Open(k) => *k == l.at && merged.is_none(),
            Item::Merged(m) => Some(*m) == merged,
            Item::Head(..) => false,
        })
    }

    /// The rows.
    pub(crate) fn merge_finder_list(&mut self, ui: &mut egui::Ui) -> Option<Pick> {
        let t0 = sysdirs::clock::Instant::now();
        let at = self.merge_finder_at();
        let f = &mut self.merge_area.finder;
        let items = std::mem::take(&mut f.items);
        let (height, cursor, follow, text) = (f.height, f.cursor, std::mem::take(&mut f.follow), f.text.trim().to_lowercase());
        let with_folder = !text.is_empty() && f.scope == Scope::All;
        let words: Vec<&str> = text.split_whitespace().filter(|w| !w.contains(':')).collect();
        // (top edge of every row)
        let mut tops = Vec::with_capacity(items.len() + 1);
        let mut y = 0.0;
        for i in &items {
            tops.push(y);
            y += if i.is_head() { GROUP_H } else { ROW_H };
        }
        let whole = y;
        let mut pick = None;
        let mut pictures = Vec::new();
        let n_open = self.merge_area.series.entries.iter().filter(|s| s.group() != Group::Done).count();
        let list = egui::ScrollArea::vertical().id_salt("merge-series").max_height(height).min_scrolled_height(height).auto_shrink([false, false]).show_viewport(ui, |ui, view| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let width = lr::visible_width(ui);
            let (area, _) = ui.allocate_exact_size(egui::vec2(width, whole.max(ROW_H)), egui::Sense::hover());
            if items.is_empty() && !self.lib.merge_search_busy() {
                ui.painter().text(area.left_top() + egui::vec2(0.0, 14.0), egui::Align2::LEFT_CENTER, crate::tr("Keine"), egui::FontId::proportional(lr::UI_SIZE), lr::TEXT_DIM());
                return;
            }
            let place = |k: usize| Rect::from_min_size(area.min + egui::vec2(0.0, tops[k]), egui::vec2(width, if items[k].is_head() { GROUP_H } else { ROW_H }));
            if let Some(k) = cursor.or(at).filter(|_| follow) {
                // (not under the name of its group, which stays on top)
                let r = place(k);
                ui.scroll_to_rect(Rect::from_min_max(r.min - egui::vec2(0.0, GROUP_H), r.max), None);
            }
            let first = tops.partition_point(|t| *t <= view.top()).saturating_sub(1);
            for k in first..items.len() {
                if tops[k] > view.bottom() {
                    break;
                }
                let rect = place(k);
                let (id, menu) = match &items[k] {
                    Item::Head(name, n) => {
                        head(ui, rect, name, *n, false);
                        continue;
                    }
                    Item::Open(i) => (ui.scope_id().with(("open", *i)), None),
                    Item::Merged(i) => (ui.scope_id().with(("merged", *i)), Some(*i)),
                };
                let resp = ui.interact(rect, id, egui::Sense::click());
                let Some(look) = self.merge_finder_row(&items[k], with_folder) else { continue };
                if look.tex.is_none() && look.showable {
                    pictures.push(look.image);
                }
                let hovered = ui.rect_contains_pointer(rect);
                let button = match items[k] {
                    Item::Open(i) if n_open > 1 && hovered => Some((i, Rect::from_min_size(egui::pos2(rect.right() - 28.0, rect.center().y - 12.0), egui::vec2(24.0, 24.0)))),
                    _ => None,
                };
                let state = State { current: at == Some(k), hovered: hovered && look.showable, marked: cursor == Some(k), button: button.is_some() };
                if row(ui, rect, &look, state, &words) {
                    lr::hover_tip(ui, &resp, &look.whole);
                }
                if let Some((i, r)) = button {
                    // (over the row: what follows it must not move)
                    let r = lr::ghost_icon_button(&mut ui.new_child(egui::UiBuilder::new().max_rect(r)), lr::Icon::X, 24.0, 12.0, false, true);
                    lr::hover_tip(ui, &r, crate::tr("Aus der Liste nehmen"));
                    if r.clicked() {
                        pick = Some(Pick::TakeOut(i));
                    }
                }
                if resp.clicked() && look.showable && at != Some(k) {
                    pick = match items[k] {
                        Item::Open(i) => Some(Pick::Open(i)),
                        Item::Merged(i) => Some(Pick::Merged(i)),
                        Item::Head(..) => None,
                    };
                }
                if let Some(image) = menu {
                    resp.context_menu(|ui| pick = entry_menu(ui, self, image).or(pick));
                }
            }
            // the name of the group in sight stays on top
            let top = tops.partition_point(|t| *t < view.top());
            if let Some(k) = (0..top).rev().find(|k| items[*k].is_head()) {
                let Item::Head(name, n) = &items[k] else { return };
                let next = (k + 1..items.len()).find(|j| items[*j].is_head()).map_or(f32::INFINITY, |j| tops[j]);
                let y = view.top().min(next - GROUP_H);
                head(ui, Rect::from_min_size(area.min + egui::vec2(0.0, y), egui::vec2(width, GROUP_H)), name, *n, true);
            }
        });
        let f = &mut self.merge_area.finder;
        f.items = items;
        f.pointed = ui.rect_contains_pointer(list.inner_rect);
        self.lib.request_thumbnails(&pictures);
        let f = &mut self.merge_area.finder;
        f.cost.note("list", f.items.len(), t0);
        pick
    }

    /// How the row (or tile) of `item` looks.
    pub(crate) fn merge_finder_row(&mut self, item: &Item, with_folder: bool) -> Option<Look> {
        match item {
            Item::Head(..) => None,
            Item::Open(k) => {
                let s = self.merge_area.series.entries.get(*k)?;
                let (stand, image, stand_in) = (self.merge_series_stand(s), s.image(), s.stand_in);
                let (used, all) = (s.used_count(), s.frames);
                let count = if used == all { all.to_string() } else { crate::trf!("{a} von {b}", a = used, b = all) };
                let (name, kind, showable) = (s.name.clone(), s.kind, s.showable());
                // (a stack just started has no picture yet: until then that of the series)
                let tex = self.lib.thumbnail_of_image(image).or_else(|| self.lib.thumbnail_of_image(stand_in));
                let note = match stand {
                    Stand::Missing => Note::Missing,
                    Stand::Running(f) => Note::Running(f),
                    Stand::Waiting => Note::Waiting,
                    _ => Note::None,
                };
                Some(Look { whole: name.clone(), name, second: format!("{} · {count}", kind.short()), kind, count, tex, image, note, showable })
            }
            Item::Merged(image) => {
                let m = self.lib.merges.get(*image)?;
                let mut second = format!("{} · {}", m.kind.short(), m.frames());
                if with_folder {
                    second = format!("{second} · {}", self.lib.merge_folder(m.folder));
                }
                let note = match crate::merge_series::stand_of(m.file) {
                    Stand::Running(f) => Note::Running(f),
                    Stand::Waiting => Note::Waiting,
                    _ if m.missing > 0 => Note::Missing,
                    _ => Note::None,
                };
                let (name, whole) = (m.title(), m.name.clone());
                Some(Look { name, whole, second, kind: m.kind, count: m.frames().to_string(), tex: self.lib.thumbnail_of_image(*image), image: *image, note, showable: true })
            }
        }
    }

    /// Do what was picked in the list.
    pub(crate) fn merge_finder_picked(&mut self, pick: Pick) {
        if let (Pick::Open(_) | Pick::Merged(_), true) = (pick, self.merge_area.overview.open) {
            (self.merge_area.overview.open, self.merge_area.overview.behind) = (false, true);
        }
        match pick {
            Pick::Open(k) => self.merge_series_show(k),
            Pick::Merged(image) => self.merge_series_open_merged(image),
            Pick::TakeOut(k) => self.merge_series_drop(k),
            Pick::InGrid(image) => self.merge_show_in_grid(image),
            Pick::Collection(id, image) => self.lib.put_into_collection(id, image),
            Pick::Overview => self.merge_overview_open(),
        }
    }
}

/// Right click on a merged photo of the list.
pub(crate) fn entry_menu(ui: &mut egui::Ui, app: &App, image: i64) -> Option<Pick> {
    let mut pick = None;
    if lr::menu_item(ui, crate::tr("Im Raster zeigen"), "", true) {
        pick = Some(Pick::InGrid(image));
    }
    let collections = app.lib.collections_to_fill();
    if collections.is_empty() {
        return pick;
    }
    ui.menu_button(crate::tr("Zur Sammlung hinzufügen"), |ui| {
        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
            for (id, name) in &collections {
                if lr::menu_item(ui, name, "", true) {
                    pick = Some(Pick::Collection(*id, image));
                }
            }
        });
    });
    pick
}

/// What differs from "finished".
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Note {
    None,
    /// a photo it needs is not there
    Missing,
    Running(f32),
    Waiting,
}

impl Note {
    pub fn text(self) -> String {
        match self {
            Note::None => String::new(),
            Note::Missing => crate::tr("Aufnahme fehlt").to_string(),
            Note::Running(f) => format!("{} %", (f * 100.0).floor() as u32),
            Note::Waiting => crate::tr("wartet").to_string(),
        }
    }

    pub fn color(self) -> egui::Color32 {
        if self == Note::Missing { lr::STATE_WARN() } else { lr::TEXT_DIM() }
    }
}

pub(crate) struct Look {
    pub name: String,
    /// for the tooltip of a name that had to be shortened
    pub whole: String,
    pub second: String,
    pub kind: Kind,
    /// how many frames ("7 von 8")
    pub count: String,
    pub tex: Option<egui::TextureHandle>,
    pub image: i64,
    pub note: Note,
    pub showable: bool,
}

#[derive(Clone, Copy)]
struct State {
    current: bool,
    hovered: bool,
    /// the arrow keys are on it
    marked: bool,
    /// a button stands at its end
    button: bool,
}

fn head(ui: &egui::Ui, rect: Rect, name: &str, n: usize, floating: bool) {
    let p = ui.painter();
    if floating {
        p.rect_filled(rect, 0.0, lr::PANEL());
    }
    let text = if n > 0 { format!("{name} · {}", crate::dialog::number(n)) } else { name.to_string() };
    let text = lr::caps(p, &text, lr::semibold(lr::SMALL_SIZE), lr::SUBHEAD_LABEL());
    p.galley(egui::pos2(rect.left(), rect.center().y - text.size().y / 2.0), text, lr::SUBHEAD_LABEL());
}

/// One row: picture, name, kind and number, what is not as usual. Returns whether the name had to be shortened.
fn row(ui: &egui::Ui, rect: Rect, look: &Look, state: State, words: &[&str]) -> bool {
    let p = ui.painter();
    if state.current || state.hovered {
        p.rect_filled(rect, lr::RADIUS_INNER, lr::gray(if state.current { 0x34 } else { 0x22 }));
    }
    if state.marked {
        p.rect_stroke(rect, lr::RADIUS_INNER, egui::Stroke::new(1.0, lr::TEXT()), egui::StrokeKind::Inside);
    }
    let th = Rect::from_min_size(egui::pos2(rect.left() + 4.0, rect.center().y - PICTURE.y / 2.0), PICTURE);
    p.rect_filled(th, 0.0, lr::gray(0x0c));
    if let Some(t) = &look.tex {
        p.image(t.id(), th, crate::merge_area_panels::filling(t, th), egui::Color32::WHITE);
    }
    let left = th.right() + 8.0;
    let end = if state.button { rect.right() - 30.0 } else { rect.right() - 6.0 };
    let font = egui::TextStyle::Body.resolve(ui.style());
    let short = tail_ellipsis(p, &look.name, &font, (end - left).max(20.0));
    let color = if state.current || state.marked { lr::TEXT_STRONG() } else { lr::TEXT() };
    let at = egui::pos2(left, rect.top() + 13.0);
    let g = p.layout_no_wrap(short.clone(), font.clone(), color);
    let top_left = egui::pos2(at.x, at.y - g.size().y / 2.0);
    for r in found(&short, words) {
        let x = |n: usize| p.layout_no_wrap(short[..n].to_string(), font.clone(), color).size().x;
        p.rect_filled(Rect::from_min_max(egui::pos2(left + x(r.start), at.y - 8.0), egui::pos2(left + x(r.end), at.y + 8.0)), 2.0, lr::SEG_ACTIVE());
    }
    p.galley(top_left, g, color);
    let small = egui::FontId::proportional(lr::SMALL_SIZE);
    let y = rect.top() + 31.0;
    let says = p.text(egui::pos2(end, y), egui::Align2::RIGHT_CENTER, look.note.text(), small.clone(), look.note.color());
    let room = (says.left() - 8.0 - left).max(20.0);
    p.text(egui::pos2(left, y), egui::Align2::LEFT_CENTER, lr::middle_ellipsis_font(p, &look.second, &small, room), small, lr::TEXT_DIM());
    if let Note::Running(f) = look.note {
        let line = Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - 2.0), egui::pos2(rect.left() + rect.width() * f.clamp(0.0, 1.0), rect.bottom()));
        p.rect_filled(line, 0.0, lr::TEXT());
    }
    short != look.name
}

/// `text` cut to `width`, more of it at the front than at the end: the numbers there tell names apart.
pub(crate) fn tail_ellipsis(p: &egui::Painter, text: &str, font: &egui::FontId, width: f32) -> String {
    let fits = |s: &str| p.layout_no_wrap(s.to_string(), font.clone(), lr::TEXT()).size().x <= width;
    if fits(text) {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let cut = |n: usize| {
        let front = n / 3;
        chars[..front].iter().chain(['…'].iter()).chain(&chars[chars.len() - (n - front)..]).collect::<String>()
    };
    let (mut lo, mut hi) = (0, chars.len().saturating_sub(1));
    while lo < hi {
        let n = (lo + hi).div_ceil(2);
        if fits(&cut(n)) { lo = n } else { hi = n - 1 }
    }
    cut(lo)
}

/// Where the words searched for stand in `text` (bytes).
fn found(text: &str, words: &[&str]) -> Vec<std::ops::Range<usize>> {
    let lower = text.to_lowercase();
    if lower.len() != text.len() {
        return Vec::new();
    }
    words.iter().filter_map(|w| lower.find(w).map(|a| a..a + w.len())).filter(|r| text.is_char_boundary(r.start) && text.is_char_boundary(r.end)).collect()
}

/// The entry of a merged photo.
pub(crate) fn of_merge(m: &Merge) -> Series {
    Series { kind: m.kind, merged: Some(m.image), done: true, name: m.name.clone(), frames: m.frames(), at: m.capture.as_deref().and_then(library::pairs::seconds).unwrap_or(0), ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merges(n: i64) -> Merges {
        let m = |i: i64| Merge { file: i, image: 1000 + i, kind: if i % 3 == 0 { Kind::Hdr } else { Kind::Focus }, name: format!("farn_{i:03}-Focus"), sources: vec![1, 2, 3], missing: 0, folder: i % 2, capture: Some(format!("2026-{:02}-10T10:00:00", 1 + i % 10)) };
        Merges::of((0..n).map(m).collect())
    }

    fn finder(n: i64) -> (Finder, Merges) {
        let m = merges(n);
        let mut f = Finder::default();
        f.enter(Some(("herbst".into(), m.all().iter().filter(|m| m.folder == 0).map(|m| m.image).collect())));
        (f, m)
    }

    fn arrange(f: &mut Finder, m: &Merges, open: Vec<(Group, usize, &str)>, hits: Option<&HashSet<i64>>) {
        f.arrange(&Facts { merges: m, open, busy: HashSet::new(), hits, wide: None }, 0);
    }

    #[test]
    fn open_first_then_months_newest_first() {
        let (mut f, m) = finder(7);
        arrange(&mut f, &m, vec![(Group::Found, 1, "A … B"), (Group::Open, 0, "C … D")], None);
        assert_eq!(f.counts, (4, 7));
        assert_eq!(f.items[..4], [Item::Head(crate::tr("Offen").into(), 0), Item::Open(0), Item::Head(crate::tr("Im Ordner").into(), 0), Item::Open(1)]);
        let months: Vec<&Item> = f.items[4..].iter().filter(|i| i.is_head()).collect();
        assert_eq!(months.len(), 4);
        assert_eq!(months[0], &Item::Head(month_title("2026-07"), 0), "few: the month does not say how many");
        let height = f.height;
        f.scope = Scope::All;
        arrange(&mut f, &m, vec![], None);
        assert_eq!(f.items.iter().filter(|i| !i.is_head()).count(), 7);
        assert_eq!(f.height, height, "the list keeps its height");
    }

    #[test]
    fn a_long_list_shows_the_last_ones_once() {
        let (mut f, m) = finder(200);
        for i in [1005, 1006, 1007, 1008] {
            f.opened(i);
        }
        arrange(&mut f, &m, vec![], None);
        assert!(!f.items.contains(&Item::Head(crate::tr("Zuletzt geöffnet").into(), 0)), "not while the list is open");
        let here = f.here.clone();
        f.enter(here);
        f.scope = Scope::All;
        arrange(&mut f, &m, vec![], None);
        assert_eq!(f.items[..4], [Item::Head(crate::tr("Zuletzt geöffnet").into(), 0), Item::Merged(1008), Item::Merged(1007), Item::Merged(1006)]);
        for i in 1000..1200 {
            assert_eq!(f.items.iter().filter(|x| **x == Item::Merged(i)).count(), 1, "{i}");
        }
        // a search: hits only, counted in both places, nothing else on top
        f.text = "farn".into();
        let hits: HashSet<i64> = [1004, 1005, 1024].into();
        arrange(&mut f, &m, vec![(Group::Open, 0, "Blatt")], Some(&hits));
        assert_eq!(f.counts, (2, 3));
        assert_eq!(f.items, [Item::Head(month_title("2026-06"), 1), Item::Merged(1005), Item::Head(month_title("2026-05"), 2), Item::Merged(1024), Item::Merged(1004)]);
        // arrow keys go over the rows, not the names of the groups
        f.step(None, true);
        f.step(None, true);
        assert_eq!(f.cursor, Some(3));
        f.step(None, false);
        assert_eq!(f.cursor, Some(1));
    }

    #[test]
    fn the_overview_shows_a_kind_a_part_and_folders() {
        let (mut f, m) = finder(30);
        f.scope = Scope::All;
        let folder = |o: i64| ["wald", "herbst"][o as usize].to_string();
        let mut lay = |shown: Shown| {
            let open = vec![(Group::Open, 0, "A"), (Group::Found, 1, "B")];
            f.arrange(&Facts { merges: &m, open, busy: HashSet::new(), hits: None, wide: Some(Wide { shown, kinds: vec![Kind::Hdr, Kind::Focus], folder: &folder }) }, 0);
            (f.parts, f.items.clone())
        };
        let (parts, items) = lay(Shown { by: GroupBy::Folder, ..Default::default() });
        assert_eq!(parts, [32, 1, 1, 30]);
        let heads: Vec<&Item> = items.iter().filter(|i| i.is_head()).collect();
        assert_eq!(heads[2..], [&Item::Head("herbst".into(), 15), &Item::Head("wald".into(), 15)]);
        let (parts, items) = lay(Shown { kind: Some(Kind::Hdr), part: Part::Open, ..Default::default() });
        assert_eq!((parts, items.len()), ([11, 1, 0, 10], 2), "the numbers stay those of the kind");
    }

    #[test]
    fn nothing_here_starts_with_all() {
        let mut f = Finder::default();
        f.enter(Some(("leer".into(), HashSet::new())));
        assert_eq!(f.scope, Scope::All);
        f.enter(Some(("herbst".into(), [1].into())));
        assert_eq!(f.scope, Scope::Here);
        f.enter(None);
        assert_eq!(f.scope, Scope::All);
    }

    #[test]
    fn hits_are_marked_where_they_stand() {
        assert_eq!(found("waldFarn_12", &["farn"]), [4..8]);
        assert!(found("Blatt", &["farn"]).is_empty());
    }
}
