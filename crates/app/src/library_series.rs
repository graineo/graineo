//! Series and stacks in the grid (and the filmstrip, which shows the same list).
//!
//! - A collapsed stack shows one tile: the cover (or, under a filter, the matching member with the best rating) with
//!   two thin edges behind the photo and a number at its bottom right ("7", filtered "3 von 7"); a small symbol says the
//!   kind (series, exposure bracket, own stack), a dot "not reviewed yet". Same tile size as every photo.
//! - An expanded stack: its members in file order (merged results first) or in the order the user gave them, cover first
//!   (`library_series_order.rs`), whatever the grid's sort direction, numbered 1/7 … 7/7 in that order, on a slightly lighter ground with a thin bracket line below, across line breaks.
//! - Only one photo of a stack shown (filter, source): it stands as a photo of its own, without marks.
//! - While comparing, every stack of a compared photo stands open with all its members (`SeriesView::held`).
//! - Commands: S toggles the stack of the active photo, ⇧S all stacks, ⌘G bundles the selection, ⇧⌘G dissolves,
//!   ⌥ + rating key rates the whole series, ⌥T makes the active photo the cover; context menu "Als Titelfoto", "Aus Serie nehmen", "Serie teilen ab hier",
//!   "Serie sichten …". Changes go through `library::series` in the background and are undone with ⌘Z.
//! - Exporting, deleting or moving a collapsed stack asks: only the top photo, or the whole series?
//!
//! Submodule of `library_ui` (accesses its fields).

use super::*;
use library::series::{self as ser, Kind as StackKind, Stack};

/// Place of a shown photo in its stack.
#[derive(Clone, Copy, Debug)]
pub(super) struct Mark {
    /// index into `SeriesView::stacks`
    pub stack: usize,
    /// 1-based place among the shown pictures of the stack (cover = 1), see [`shown_order`]; 0: a photo merged of the
    /// others, which is none of them
    pub pos: usize,
    /// pictures of the stack ([`LibraryView::stack_pictures`]), without what was merged of them
    pub total: usize,
    /// those that are shown (filter, source); a virtual copy shares the place of its original
    pub shown: usize,
    pub collapsed: bool,
    /// expanded: first / last tile of the stack in the grid (ends of the bracket line)
    pub first: bool,
    pub last: bool,
    /// expanded: every second group in the grid (the two tones of the group ground alternate)
    pub alt: bool,
    /// held open by the comparison (photos of it are compared): expanded whatever its own state
    pub held: bool,
}

/// The same tone, brighter by `k` (0 = unchanged, 1 = twice as bright): an active or selected tile keeps the colour
/// of its group.
pub(super) fn lighter(c: Color32, k: f32) -> Color32 {
    let f = |v: u8| (v as f32 * (1.0 + k)).round().min(255.0) as u8;
    Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()))
}

/// Gap left at the ends of a group (between neighbouring groups).

/// A member file of a stack as the grid orders it.
#[derive(Clone, Copy, Debug)]
struct Member {
    file: i64,
    /// index into `SeriesView::stacks`
    stack: usize,
    /// place in the order of the stack ([`LibraryView::series_members`])
    order: usize,
}

/// Order of the shown pictures of one stack (files, each once), in the order of the stack. The tile numbers
/// are the places in this list, so they have no gaps when members are hidden.
fn shown_order(mut shown: Vec<Member>) -> Vec<i64> {
    shown.sort_by_key(|m| (m.order, m.file));
    shown.dedup_by_key(|m| m.file);
    shown.into_iter().map(|m| m.file).collect()
}

/// What an export, delete, move or paste should do with a collapsed stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScopeKind {
    Export,
    Delete,
    Move,
    Copy,
    PasteSettings,
    PasteMetadata,
}

pub(super) struct ScopeAsk {
    kind: ScopeKind,
    /// members hidden behind the collapsed tiles of the target
    hidden: Vec<i64>,
    /// stacks to open when the whole series is meant
    stacks: Vec<i64>,
}

/// Commands on stacks (keys, context menu, number on the tile).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StackCmd {
    Toggle,
    Cover,
    TakeOut,
    Split,
    Review,
    Group,
    Dissolve,
    /// back to the file order
    ResetOrder,
}

#[derive(Default)]
pub(super) struct SeriesView {
    pub(super) stacks: Vec<Stack>,
    /// image → index into `stacks`
    pub(super) by_image: HashMap<i64, usize>,
    /// shown image → its place (filled by the filter)
    pub(super) marks: HashMap<i64, Mark>,
    /// a load of the stacks on its way: its number ([`Self::loads`]) and the channel
    loading: Option<(u64, std::sync::mpsc::Receiver<Vec<Stack>>)>,
    seen: Option<u64>,
    /// loads started so far (each load gets the next number)
    loads: u64,
    /// open / closed states written here and not yet seen in a load started after the write finished: a load that
    /// read the database before (a race with the background writer) must not turn them back
    pending: HashMap<i64, Pending>,
    /// own orders written here and not yet seen in a load started after the write finished (as [`Self::pending`])
    pending_orders: HashMap<i64, PendingOrder>,
    /// writes of open / closed states and orders started so far (the token of each)
    writes: u64,
    pub(super) ask: Option<ScopeAsk>,
    /// stacks (ids) opened in the view "Serien" (one tile per series there; only in memory, every stack starts closed
    /// there and the stored state of the other views stays as it is)
    pub(super) view_open: HashSet<i64>,
    /// "Alle offenen Serien übernehmen …" asks about these stacks (ids) (library_series_accept.rs)
    pub(super) accept_ask: Option<Vec<i64>>,
    /// the question was answered: the next export/delete goes through without asking
    answered: bool,
    /// stacks (ids) held open while the comparison is shown: every stack a compared photo belongs to stands expanded
    /// in the grid and the filmstrip with all its members, so that others of it can be taken in (⌘-click). Only in
    /// memory: closing the comparison brings back each stack's own state.
    pub(super) held: HashSet<i64>,
    /// photos compared (also outside any stack): they stand in the filmstrip while comparing, also when the source
    /// or a filter would hide them (a selection made in another folder)
    pub(super) held_photos: HashSet<i64>,
    /// members of the active photo's stack at the last filtering: where the active photo goes when it drops out
    pub(super) active_peers: Vec<i64>,
    /// test aid `GRAINEO_SERIES_TEST="compare=…"`: photos to compare and since when it waits
    test_compare: Option<(sysdirs::clock::Instant, Vec<i64>)>,
    /// test aid `GRAINEO_SERIES_TEST="expand@<s>;accept@<s>;acceptgo@<s>"`: steps due at these seconds after the
    /// stacks came (open the first series shown, ask "Alle ungesichteten übernehmen …", take over without asking)
    test_steps: Vec<(sysdirs::clock::Instant, String)>,
    /// stack (id) opened by ⌥←/→ only in memory: it closes again as soon as the active photo leaves it
    pub(super) peek: Option<i64>,
    /// ⌥←/→ went into this stack (id): after the next filtering its first (forward) or last member becomes active;
    /// `from`: the step started on this tile (the cover) – then its neighbour in file order becomes active
    pub(super) enter: Option<Enter>,
    /// a stack was opened or closed: the filmstrip keeps the stack where it stands (taken by the app)
    pub(super) strip_keep: Option<sysdirs::clock::Instant>,
}

/// An open / closed state written in the background ([`SeriesView::pending`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pending {
    collapsed: bool,
    /// the write that stores it
    token: u64,
    /// the write finished: loads with this number or higher read it from the database
    from_load: Option<u64>,
}

/// An own order written in the background ([`SeriesView::pending_orders`]).
#[derive(Clone, Debug)]
struct PendingOrder {
    images: Vec<i64>,
    cover: i64,
    token: u64,
    from_load: Option<u64>,
}

/// Pending step into a stack ([`SeriesView::enter`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Enter {
    pub(super) stack: i64,
    pub(super) forward: bool,
    pub(super) from: Option<i64>,
}

impl SeriesView {
    pub(super) fn set(&mut self, stacks: Vec<Stack>) {
        self.by_image.clear();
        for (k, s) in stacks.iter().enumerate() {
            for &i in &s.images {
                self.by_image.insert(i, k);
            }
        }
        self.stacks = stacks;
    }

    /// Stacks read again from the database (load number `load`): states only in memory stay – a stack opened by ⌥
    /// ([`Self::peek`]) and open / closed states whose write this load may not have seen yet.
    pub(super) fn adopt(&mut self, mut stacks: Vec<Stack>, load: u64) {
        self.pending.retain(|_, p| p.from_load.is_none_or(|f| load < f));
        self.pending_orders.retain(|_, p| p.from_load.is_none_or(|f| load < f));
        for s in &mut stacks {
            if let Some(p) = self.pending_orders.get(&s.id).filter(|p| s.images.contains(&p.cover)) {
                let place = |b: &i64| p.images.iter().position(|x| x == b).unwrap_or(usize::MAX);
                s.images.sort_by_key(place);
                (s.ordered, s.cover, s.cover_by_user) = (true, Some(p.cover), true);
            }
            if let Some(p) = self.pending.get(&s.id) {
                s.collapsed = p.collapsed;
            }
            if self.peek == Some(s.id) {
                s.collapsed = false;
            }
        }
        self.set(stacks);
    }

    /// A write of open / closed states starts (stacks `ids`): its token for [`Self::write_done`].
    fn write_started(&mut self, ids: &[i64], collapsed: bool) -> u64 {
        self.writes += 1;
        let token = self.writes;
        for &id in ids {
            self.pending.insert(id, Pending { collapsed, token, from_load: None });
        }
        token
    }

    /// A write of the user's order of stack `id` starts: its token for [`Self::write_done`].
    pub(super) fn order_started(&mut self, id: i64, images: Vec<i64>, cover: i64) -> u64 {
        self.writes += 1;
        self.pending_orders.insert(id, PendingOrder { images, cover, token: self.writes, from_load: None });
        self.writes
    }

    /// The write `token` finished: the next load reads its states (failed: the database's state counts again).
    pub(super) fn write_done(&mut self, token: u64, ok: bool) {
        let next = self.loads + 1;
        self.pending_orders.retain(|_, p| {
            if p.token == token {
                p.from_load = Some(next);
            }
            p.token != token || ok
        });
        self.pending.retain(|_, p| {
            if p.token != token {
                return true;
            }
            p.from_load = Some(next);
            ok
        });
    }

    /// The stored state of stack `k` (a stack opened by ⌥ only in memory is stored collapsed).
    pub(super) fn stored_collapsed(&self, k: usize) -> bool {
        let s = &self.stacks[k];
        s.collapsed || self.peek == Some(s.id)
    }

    /// Stack (index) of an image.
    pub(super) fn of(&self, image: i64) -> Option<usize> {
        self.by_image.get(&image).copied()
    }

    /// Number of series not reviewed yet.
    pub(super) fn open_count(&self) -> usize {
        self.stacks.iter().filter(|s| s.is_series() && s.reviewed.is_none()).count()
    }
}

/// Text for the length of a series ("12 s", "2 min 5 s").
fn span_text(s: i64) -> String {
    if s < 60 {
        format!("{s} s")
    } else if s % 60 == 0 {
        format!("{} min", s / 60)
    } else {
        format!("{} min {} s", s / 60, s % 60)
    }
}

/// Explanation of a stack: why the photos belong together.
/// `n`: pictures of the stack ([`LibraryView::stack_pictures`]).
pub(super) fn reason_text(s: &Stack, n: usize) -> String {
    let r = &s.reason;
    match s.kind {
        StackKind::Bracket => crate::trf!(
            "Belichtungsreihe: {n} Fotos, {k} Stufen über {ev} EV",
            n = n,
            k = r.ev_steps.unwrap_or(0),
            ev = crate::menu::i18n::format::decimal(crate::menu::i18n::language(), r.ev_range.unwrap_or(0.0) as f64, 1)
        ),
        StackKind::Series => {
            let span = span_text(r.span_s);
            match r.sim_min {
                Some(sim) if r.model != "time" => crate::trf!("Serie: {n} Fotos in {t}, gleiches Motiv (Ähnlichkeit {s})", n = n, t = span, s = crate::menu::i18n::format::decimal(crate::menu::i18n::language(), sim as f64, 2)),
                _ => crate::trf!("Serie: {n} Fotos in {t} (nur nach Zeit, Bildinhalt noch unbekannt)", n = n, t = span),
            }
        }
        StackKind::Manual if s.origin == "lightroom" => crate::trf!("Stapel aus Lightroom: {n} Fotos", n = n),
        StackKind::Manual => crate::trf!("Stapel: {n} Fotos", n = n),
    }
}

/// The reason line of a stack number's tooltip: only what the button (kind symbol, number) does not say already –
/// the exposure range of a bracket, the span and likeness of a series, the origin of a Lightroom stack; `None` for an
/// own stack (its symbol and number say it all).
fn reason_short(s: &Stack) -> Option<String> {
    let r = &s.reason;
    match s.kind {
        StackKind::Bracket => r.ev_range.map(|ev| crate::trf!("Belichtungsreihe über {ev} EV", ev = crate::menu::i18n::format::decimal(crate::menu::i18n::language(), ev as f64, 1))),
        StackKind::Series => {
            let span = span_text(r.span_s);
            Some(match r.sim_min {
                Some(_) if r.model != "time" => crate::trf!("Serie in {t}, gleiches Motiv", t = span),
                _ => crate::trf!("Serie in {t}, nur nach Zeit", t = span),
            })
        }
        StackKind::Manual if s.origin == "lightroom" => Some(crate::tr("Stapel aus Lightroom").to_string()),
        StackKind::Manual => None,
    }
}

/// Menu and tooltip texts named after the kind of a stack: an exposure bracket is a
/// "Reihe", an automatic series a "Serie", an own (or Lightroom) stack a "Stapel".
pub(super) struct KindTexts {
    pub(super) open: &'static str,
    pub(super) close: &'static str,
    pub(super) review: &'static str,
    pub(super) take_out: &'static str,
    pub(super) split: &'static str,
    pub(super) dissolve: &'static str,
}

pub(super) fn kind_texts(kind: StackKind) -> KindTexts {
    match kind {
        StackKind::Bracket => KindTexts {
            open: crate::tr("Reihe aufklappen"),
            close: crate::tr("Reihe zuklappen"),
            review: crate::tr("Reihe auswählen und vergleichen"),
            take_out: crate::tr("Aus Reihe nehmen"),
            split: crate::tr("Reihe teilen ab hier"),
            dissolve: crate::tr("Reihe auflösen"),
        },
        StackKind::Series => KindTexts {
            open: crate::tr("Serie aufklappen"),
            close: crate::tr("Serie zuklappen"),
            review: crate::tr("Serie auswählen und vergleichen"),
            take_out: crate::tr("Aus Serie nehmen"),
            split: crate::tr("Serie teilen ab hier"),
            dissolve: crate::tr("Serie auflösen"),
        },
        StackKind::Manual => KindTexts {
            open: crate::tr("Stapel aufklappen"),
            close: crate::tr("Stapel zuklappen"),
            review: crate::tr("Stapel auswählen und vergleichen"),
            take_out: crate::tr("Aus Stapel nehmen"),
            split: crate::tr("Stapel teilen ab hier"),
            dissolve: crate::tr("Stapel auflösen"),
        },
    }
}

/// Text of the open / close command of a stack.
pub(super) fn toggle_text(kind: StackKind, collapsed: bool) -> &'static str {
    let t = kind_texts(kind);
    if collapsed { t.open } else { t.close }
}

/// Is the stack collapsed in the grid? The source "Serien" (`series_view`) shows every stack as one tile unless it was
/// opened there (`view_open`); elsewhere its stored state counts.
fn collapsed(s: &Stack, series_view: bool, view_open: &HashSet<i64>) -> bool {
    if series_view { !view_open.contains(&s.id) } else { s.collapsed }
}

impl LibraryView {
    /// A camera JPEG folded into its RAW (RAW+JPEG stacks on): no picture of its own, it follows the RAW.
    pub(super) fn folded_jpeg(&self, image: i64) -> bool {
        self.stack && self.index.get(&image).is_some_and(|&i| self.rows[i].jpeg_for.is_some())
    }

    /// Series not reviewed yet (the note at the end of a long search).
    pub fn unreviewed_series(&self) -> usize {
        self.series.open_count()
    }

    /// Pictures of a stack as the grid counts them: members in the library; a camera JPEG folded into its RAW is
    /// part of that picture (the grouping puts both files of a RAW+JPEG shot into the stack).
    pub(super) fn stack_pictures(&self, s: &Stack) -> usize {
        s.images.iter().filter(|&&i| self.index.contains_key(&i) && !self.folded_jpeg(i)).count()
    }

    /// Every frame: read the stacks again when the series job or a command changed them (background, read-only).
    pub(super) fn series_poll(&mut self) {
        // a stack opened by ⌥←/→ closes again once the active photo left it (also by a click or a plain arrow)
        self.series_peek_check();
        // the view "Serien" is open: the user waits for the series, the job works one class higher; the frames go
        // on while it runs (otherwise an idle window would let the class drop back)
        if self.source == Source::Series {
            crate::series_job::watched_now();
            if crate::series_job::display_active() {
                if let Some(c) = &self.quick_ctx {
                    c.request_repaint_after(std::time::Duration::from_secs(1));
                }
            }
        }
        self.series_test_steps();
        self.series_test_view();
        if self.series.test_compare.as_ref().is_some_and(|(t, _)| t.elapsed() > std::time::Duration::from_secs(3)) {
            if let Some((_, ids)) = self.series.test_compare.take() {
                if let Some(&first) = ids.first() {
                    self.active = Some(first);
                    self.selection = ids.iter().copied().collect();
                    self.nothing_selected = false;
                    self.request_compare(None, None);
                }
            }
        }
        if let Some((load, rx)) = &self.series.loading {
            let load = *load;
            match rx.try_recv() {
                Ok(v) => {
                    self.series.loading = None;
                    let first = self.series.stacks.is_empty() && !v.is_empty();
                    self.series.adopt(v, load);
                    self.refilter = true;
                    // the grid changes now (members together, collapsed stacks shorter): one more frame at once, so
                    // the scroll area settles before the next click (otherwise it clamped its offset only in the frame
                    // of the next click and the grid jumped under the pointer: a wrong photo was chosen)
                    if let Some(c) = &self.quick_ctx {
                        c.request_repaint();
                    }
                    if first {
                        self.series_test();
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.series.loading = None,
            }
        }
        let g = crate::series_job::generation();
        if self.series.loading.is_some() || self.series.seen == Some(g) {
            return;
        }
        let Some(path) = self.db.as_ref().map(|d| d.path.clone()) else { return };
        self.series.seen = Some(g);
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.quick_ctx.clone();
        let started = sysdirs::thread::Builder::new()
            .name("serien-laden".into())
            .spawn(move || {
                let v = Db::read_only(&path).map_err(|e| e.to_string()).and_then(|db| ser::load(&db.conn));
                match v {
                    Ok(v) => {
                        let _ = tx.send(v);
                    }
                    Err(e) => engine::log(&format!("series: loading failed: {e}")),
                }
                if let Some(c) = ctx {
                    c.request_repaint();
                }
            })
            .is_ok();
        if started {
            self.series.loads += 1;
            self.series.loading = Some((self.series.loads, rx));
        }
    }

    /// The filtered list with stacks applied: a collapsed stack keeps one tile, an expanded one shows its members
    /// together in their own order ([`Self::series_members`]). Fills the marks for drawing. "Ähnliche Fotos", "Duplikate"
    /// and "Zusammengefügt" show every photo on its own.
    pub(super) fn series_collapse(&mut self, v: Vec<usize>) -> Vec<usize> {
        self.series.marks.clear();
        let forced = self.source == Source::Series;
        let held = |s: &Stack| self.compare.is_some() && self.series.held.contains(&s.id);
        if self.series.stacks.is_empty() || matches!(self.source, Source::Similar(_) | Source::Duplicates | Source::Merged) {
            return if forced { Vec::new() } else { v };
        }
        let rows = &self.rows;
        let st = &self.series;
        // each member's file: its stack and its place in the file order (virtual copies follow their original
        // through the file)
        let mut member: HashMap<i64, Member> = HashMap::new();
        for k in 0..st.stacks.len() {
            for (j, file) in self.series_members(k).into_iter().filter_map(|b| self.index.get(&b).map(|&ri| rows[ri].file)).enumerate() {
                member.insert(file, Member { file, stack: k, order: j });
            }
        }
        let stack_of = |z: &Row| -> Option<Member> {
            if let Some(&k) = st.by_image.get(&z.image) {
                return member.get(&z.file).copied().filter(|m| m.stack == k);
            }
            z.copy.as_ref().and_then(|_| member.get(&z.file).copied())
        };
        let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
        for &i in &v {
            if let Some(m) = stack_of(&rows[i]) {
                members.entry(m.stack).or_default().push(i);
            }
        }
        // a stack of which only one picture is shown here is no stack in this view: the photo stands as a photo of its
        // own – no number, no ground, nothing to expand (the others are hidden by a filter or the source, or are no
        // longer in the library). Before, such a tile said "1/1" and a click "expanded" it to the same photo. The view
        // "Serien" keeps every stack with at least two pictures in the library (its click compares all of them).
        members.retain(|&k, vis| {
            let s = &st.stacks[k];
            if forced && !held(s) {
                return self.stack_pictures(s) >= 2;
            }
            vis.iter().map(|&r| rows[r].file).collect::<HashSet<_>>().len() >= 2
        });
        // place of each shown picture (file → 0-based), counted over the shown pictures only: the numbers on the tiles
        // run 1, 2, 3 … without gaps, also when members are hidden (filter, source, a camera JPEG folded into its RAW)
        let mut rank: HashMap<i64, usize> = HashMap::new();
        for vis in members.values() {
            let shown: Vec<Member> = vis.iter().filter_map(|&r| stack_of(&rows[r])).collect();
            for (p, file) in shown_order(shown).into_iter().enumerate() {
                rank.insert(file, p);
            }
        }
        // a photo merged of the others does not count: "5" says how many were shot (all of them results: they do)
        let result = |r: usize| rows[r].status as i64 == library::merge::STATUS_VIRTUAL;
        let number = |z: &Row, vis: &[usize]| -> usize {
            let at = rank.get(&z.file).copied().unwrap_or(usize::MAX);
            let before = vis.iter().filter(|&&r| result(r) && rank.get(&rows[r].file).is_some_and(|q| *q < at)).map(|&r| rows[r].file).collect::<HashSet<_>>().len();
            at.saturating_sub(before).saturating_add(1)
        };
        let place = |z: &Row| rank.get(&z.file).copied().unwrap_or(usize::MAX);
        let mut out = Vec::with_capacity(v.len());
        let mut marks = HashMap::new();
        let mut done: HashSet<usize> = HashSet::new();
        let mut expanded_groups = 0usize;
        for &i in &v {
            let Some(k) = stack_of(&rows[i]).map(|m| m.stack).filter(|k| members.contains_key(k)) else {
                if !forced {
                    out.push(i);
                }
                continue;
            };
            if !done.insert(k) {
                continue;
            }
            let s = &st.stacks[k];
            let vis = &members[&k];
            let shot = vis.iter().any(|&r| !result(r));
            let counts = |r: usize| !(shot && result(r));
            let total = if shot { s.images.iter().filter(|i| self.index.get(i).is_some_and(|&r| !result(r)) && !self.folded_jpeg(**i)).count() } else { self.stack_pictures(s) };
            // pictures shown (a virtual copy shares the place of its original)
            let shown = vis.iter().filter(|&&r| counts(r)).map(|&r| rows[r].file).collect::<HashSet<_>>().len();
            let pos = |r: usize| if !counts(r) { 0 } else if shot { number(&rows[r], vis) } else { place(&rows[r]).saturating_add(1) };
            let hold = held(s);
            if collapsed(s, forced, &st.view_open) && !hold {
                let top = s.top();
                // the cover if it matches the filter, else the matching original rated best
                let rep = vis
                    .iter()
                    .copied()
                    .find(|&r| rows[r].image == top)
                    .or_else(|| vis.iter().copied().filter(|&r| rows[r].copy.is_none()).max_by_key(|&r| ((rows[r].flag == 1) as u8, rows[r].stars, std::cmp::Reverse(place(&rows[r])))))
                    .unwrap_or(vis[0]);
                out.push(rep);
                marks.insert(rows[rep].image, Mark { stack: k, pos: pos(rep), total, shown, collapsed: true, first: true, last: true, alt: false, held: false });
            } else {
                let mut ordered = vis.clone();
                ordered.sort_by_key(|&r| (place(&rows[r]), rows[r].copy.is_some(), rows[r].image));
                let n = ordered.len();
                for (j, &r) in ordered.iter().enumerate() {
                    out.push(r);
                    marks.insert(rows[r].image, Mark { stack: k, pos: pos(r), total, shown, collapsed: false, first: j == 0, last: j + 1 == n, alt: expanded_groups % 2 == 1, held: hold });
                }
                expanded_groups += 1;
            }
        }
        if forced {
            // "Serien": not reviewed first, newest first
            // (a series held open by the comparison keeps its members together in their order)
            out.sort_by_key(|&r| {
                let m = marks.get(&rows[r].image);
                let s = m.map(|m| &st.stacks[m.stack]);
                (s.is_some_and(|s| s.reviewed.is_some()), std::cmp::Reverse(s.and_then(|s| s.day.clone())), s.map(|s| s.top()), m.map(|m| m.pos), rows[r].image)
            });
        }
        self.series.marks = marks;
        self.series_enter_resolve(&out);
        out
    }

    /// Ground behind the tiles of an expanded stack (before the cell is drawn): one tinted surface
    /// over the whole group (the tile itself takes the same tone, see [`Self::group_tone`]), rounded and with a gap at
    /// the group's ends, open at a line break.
    pub(super) fn paint_series_ground(&self, p: &egui::Painter, rect: egui::Rect, image: i64, row_start: bool, row_end: bool) {
        let Some(m) = self.series.marks.get(&image).filter(|m| !m.collapsed) else { return };
        // the same box as the card (`card_parts`: the cell less 3 pt) at the group's ends and top/bottom, so the
        // rounded ends close exactly with the hover/selection fill of the first and last card
        let card = super::card_parts(rect, 0.0).card;
        // a group broken over two rows ends at the row's edges like at its own ends (no square corner beside a
        // rounded card)
        let (start, end) = (m.first || row_start, m.last || row_end);
        let r = egui::Rect::from_min_max(egui::pos2(if start { card.left() } else { rect.left() }, card.top()), egui::pos2(if end { card.right() } else { rect.right() }, card.bottom()));
        let round = |end: bool| if end { crate::lr::RADIUS_TILE as u8 } else { 0 };
        let corners = egui::CornerRadius { nw: round(start), sw: round(start), ne: round(end), se: round(end) };
        p.rect_filled(r, corners, crate::lr::SERIES_TONES()[m.alt as usize]);
    }

    /// Is `image` the tile of a collapsed stack (its photo makes room for the plates, [`super::photo_rect`])?
    pub(super) fn stacked_tile(&self, image: i64) -> bool {
        self.series.marks.get(&image).is_some_and(|m| m.collapsed)
    }

    /// The tone a tile of an expanded group takes, so that the group reads as one surface.
    pub(super) fn group_tone(&self, image: i64) -> Option<Color32> {
        let m = self.series.marks.get(&image).filter(|m| !m.collapsed)?;
        Some(crate::lr::SERIES_TONES()[m.alt as usize])
    }

    /// Stack marks on a drawn cell (`ground`: the card's colour under the photo): plates and number (collapsed), place and bracket line (expanded). Returns a
    /// command when the number was clicked.
    pub(super) fn paint_series_mark(&self, ui: &egui::Ui, rect: egui::Rect, z: &Row, tex: Option<&TextureHandle>, ground: Color32) -> Option<StackCmd> {
        let m = *self.series.marks.get(&z.image)?;
        let s = &self.series.stacks[m.stack];
        let look = mark_look(&m, open_stack(&self.series.marks, self.active));
        let p = ui.painter();
        let area = super::card_parts(rect, crate::cell_info::extra_height(crate::cell_info::shown().len())).image;
        let r = match tex {
            Some(t) => {
                let sz = crate::library_turn::turned_size(t.size_vec2(), self.turned.quarters(z.image));
                super::photo_rect(area, sz, m.collapsed)
            }
            None => egui::Rect::from_center_size(area.center(), egui::vec2(area.width() * 0.8, area.width() * 0.55).min(area.size())),
        };
        if m.collapsed {
            // two filled plates behind the photo (a pile of prints)
            crate::lr::stack_plates(p, r, ground, crate::lr::stack_plate_offset(area));
        }
        // expanded: the group's ground shows that the tiles belong together (paint_series_ground)
        // number at the bottom right of the photo: "7" / "3 von 7" (shown of all) collapsed, "2/7" (place among the
        // shown) expanded. While the pointer is on the tile it becomes a button with its action ("8 ▸", "◂";
        // in the view "Serien", which shows one tile per series, "8 vergleichen"), anchored at the same corner.
        let series_view = self.source == Source::Series;
        let hot = ui.rect_contains_pointer(rect);
        let text = match (hot, m.collapsed) {
            (true, true) => format!("{} ▸", m.total),
            (true, false) => format!("{} ◂", tile_number(&m)),
            _ => tile_number(&m),
        };
        let g = p.layout_no_wrap(text, egui::FontId::proportional(10.0), if hot { crate::lr::TEXT_STRONG() } else { look.text });
        let symbol_w = if m.collapsed || m.first { 12.0 } else { 0.0 };
        let dot_w = if s.is_series() && s.reviewed.is_none() && (m.collapsed || m.first) { 8.0 } else { 0.0 };
        // expanded: the cover carries its symbol in the badge (collapsed, the tile itself stands for the cover)
        let cover = self.cover_shown(&m, z.image);
        let cover_w = if cover { COVER_MARK_W } else { 0.0 };
        // design: a small badge in the floating surface at the bottom right of the photo; under the pointer a button
        let size = egui::vec2((g.size().x + 10.0 + symbol_w + dot_w + cover_w).round(), 16.0);
        let field = egui::Rect::from_min_size(r.right_bottom() - size - egui::vec2(4.0, 4.0), size);
        let resp = ui.interact(field, egui::Id::unique(("stapel-zahl", z.image)), egui::Sense::click());
        let bg = if resp.hovered() { crate::lr::HOVER_FILL() } else if hot { crate::lr::PANEL() } else { crate::lr::PANEL_FLOAT() };
        p.rect_filled(field, 2.0, bg);
        if hot {
            p.rect_stroke(field, 2.0, egui::Stroke::new(1.0, crate::lr::FIELD_STROKE()), egui::StrokeKind::Inside);
        }
        let mut x = field.left() + 5.0;
        let cy = field.center().y;
        if dot_w > 0.0 {
            p.circle_filled(egui::pos2(x + 2.0, cy), 2.0, crate::lr::TEXT_STRONG());
            x += dot_w;
        }
        if symbol_w > 0.0 {
            paint_kind(p, egui::pos2(x + 4.5, cy), s);
            x += symbol_w;
        }
        if cover {
            paint_cover(p, x, cy, crate::lr::TEXT_STRONG());
            x += cover_w;
        }
        p.galley(egui::pos2(x, cy - g.size().y / 2.0), g, crate::lr::TEXT_STRONG());
        let tip = self.mark_tip(&m, z.image, series_view, false);
        lr::hover_tip(ui, &resp, &tip);
        if resp.clicked() {
            return Some(StackCmd::Toggle);
        }
        None
    }

    /// Does the tile of `image` carry the cover symbol? Only in an expanded stack: there every member has its own
    /// tile and nothing else tells which one stands for the stack when it is collapsed.
    fn cover_shown(&self, m: &Mark, image: i64) -> bool {
        !m.collapsed && self.series.stacks[m.stack].top() == image
    }

    /// Do the stack keys (S, N, ⇧⌘G) act on stack `k`? They take the series of the active photo, so menus and tooltips
    /// name them only there.
    fn keys_reach(&self, k: usize) -> bool {
        self.active.and_then(|a| self.series.of(a)) == Some(k)
    }

    /// Tooltip of a stack number (grid tile and filmstrip cell), at most two lines ("zu viel
    /// Geschwurbel"): what is new beyond the button – why the photos belong together ([`reason_short`]; nothing when
    /// the kind symbol and the number say it all) – then the action with its key. `strip`: without a reason line the
    /// double click of the filmstrip takes the second line.
    fn mark_tip(&self, m: &Mark, image: i64, series_view: bool, strip: bool) -> String {
        let s = &self.series.stacks[m.stack];
        // the cover of an open stack says so in the first line (its symbol stands in the badge)
        let cover = self.cover_shown(m, image);
        // the keys act on the series of the active photo: named only on that one (QA 5)
        let keys = self.keys_reach(m.stack);
        let action = if m.held {
            crate::tr("Die verglichenen Serien bleiben aufgeklappt, solange der Vergleich offen ist").to_string()
        } else if keys {
            lr::with_shortcut(toggle_text(s.kind, m.collapsed), "stack_toggle")
        } else {
            toggle_text(s.kind, m.collapsed).to_string()
        };
        // the view "Serien": comparing is the other way in (N, context menu)
        let action = if series_view && !m.held {
            let compare = if keys { lr::with_shortcut("Vergleichen", "stack_review") } else { crate::tr("Vergleichen").to_string() };
            format!("{action} · {compare}")
        } else {
            action
        };
        let title = crate::tr("Titelfoto");
        match reason_short(s) {
            Some(r) if cover => format!("{title} · {r}\n{action}"),
            Some(r) => format!("{r}\n{action}"),
            None if cover => format!("{title}\n{action}"),
            None if strip && !series_view && !m.held => {
                let double = if m.collapsed { crate::tr("Doppelklick auf die Kachel: aufklappen") } else { crate::tr("Doppelklick auf das aktive Foto: zuklappen") };
                format!("{action}\n{double}")
            }
            None => action,
        }
    }

    /// The stack number of a filmstrip cell as a button: text, tooltip (as on the grid tile, plus the double click)
    /// and whether a click acts (`false`: greyed – held open by the comparison, or nothing to fold in this view).
    pub fn strip_mark(&self, image: i64) -> Option<StripMark> {
        let m = self.series.marks.get(&image)?;
        let series_view = self.source == Source::Series;
        let usable = !m.held && self.toggle_refused(image).is_none();
        Some(StripMark { text: tile_number(m), tip: self.mark_tip(m, image, series_view, true), usable, cover: self.cover_shown(m, image) })
    }

    /// Click on the stack number of a filmstrip cell: as on the grid tile (open / close the stack; in the view
    /// "Serien" compare it). The photo selected stays.
    pub fn strip_mark_click(&mut self, image: i64) -> Vec<Action> {
        let mut actions = Vec::new();
        if self.strip_mark(image).is_some_and(|m| m.usable) {
            self.series_command(StackCmd::Toggle, image, &mut actions);
        }
        actions
    }

    /// Double click on a filmstrip cell: a collapsed stack opens; on the photo that was
    /// already active before the double click, its open stack closes (only this one). Returns the active photo when
    /// something changed.
    pub fn strip_double_click(&mut self, image: i64, was_active: bool) -> Option<i64> {
        let m = *self.series.marks.get(&image)?;
        if m.held || self.toggle_refused(image).is_some() || (!m.collapsed && !was_active) {
            return None;
        }
        self.series_command(StackCmd::Toggle, image, &mut Vec::new());
        if m.collapsed {
            // opened: the photo double-clicked (the cover) stays active
            self.active = Some(image);
        }
        self.active
    }

    /// ⌥←/→: one step through the photos as if every stack were open. On a collapsed
    /// stack – the active tile, or the tile the step reaches – the stack opens and its first (→) or last (←) member
    /// becomes active after the next filtering ([`SeriesView::enter`]); a stack opened like this closes again once
    /// the active photo leaves it ([`Self::series_peek_check`]), its stored state stays collapsed. `false`: nothing to
    /// do here (view "Serien", comparison, no active photo, end of the list) – the caller steps as before.
    pub fn series_step(&mut self, forward: bool) -> bool {
        let Some(a) = self.active else { return false };
        if self.source == Source::Series || self.compare.is_some() || self.series.enter.is_some() {
            return self.series.enter.is_some();
        }
        let Some(p) = self.position_of(a) else { return false };
        if self.peek_into(a, forward, true) {
            return true;
        }
        let q = p as isize + if forward { 1 } else { -1 };
        let Some(&r) = (q >= 0).then(|| self.visible.get(q as usize)).flatten() else { return false };
        let b = self.rows[r].image;
        self.sel_ext = None;
        self.active = Some(b);
        self.nothing_selected = false;
        self.selection.clear();
        self.to_active = true;
        self.zoom100 = false;
        self.pan = egui::Vec2::ZERO;
        self.series_peek_check();
        self.peek_into(b, forward, false);
        true
    }

    /// Open the collapsed stack whose tile is `image` for a step into it (in memory only). `own`: the step starts on
    /// that tile (then it goes on from the tile's own place among the members).
    fn peek_into(&mut self, image: i64, forward: bool, own: bool) -> bool {
        let Some(m) = self.series.marks.get(&image).copied().filter(|m| m.collapsed && !m.held) else { return false };
        if self.toggle_refused(image).is_some() {
            return false;
        }
        let s = &mut self.series.stacks[m.stack];
        s.collapsed = false;
        let id = s.id;
        // an earlier peek of another stack is closed by `series_peek_check` (the active photo left it)
        self.series.peek = Some(id);
        self.series.enter = Some(Enter { stack: id, forward, from: own.then_some(image) });
        self.series.strip_keep = Some(sysdirs::clock::Instant::now());
        self.refilter = true;
        true
    }

    /// Every frame and after a ⌥ step: a stack opened by ⌥←/→ closes again when the active photo is no longer in it.
    pub(super) fn series_peek_check(&mut self) {
        let Some(id) = self.series.peek else { return };
        if self.series.enter.is_some() {
            return;
        }
        let here = self.active.and_then(|a| self.series.of(a)).map(|k| self.series.stacks[k].id);
        if here == Some(id) {
            return;
        }
        self.series.peek = None;
        if let Some(s) = self.series.stacks.iter_mut().find(|s| s.id == id) {
            s.collapsed = true;
            self.series.strip_keep = Some(sysdirs::clock::Instant::now());
            self.refilter = true;
        }
    }

    /// After filtering: the member a ⌥ step went to (see [`Self::series_step`]). `out`: the filtered list.
    fn series_enter_resolve(&mut self, out: &[usize]) {
        let Some(e) = self.series.enter else { return };
        let Some(k) = self.series.stacks.iter().position(|s| s.id == e.stack) else {
            self.series.enter = None;
            return;
        };
        let members: Vec<i64> = out.iter().map(|&r| self.rows[r].image).filter(|b| self.series.marks.get(b).is_some_and(|m| m.stack == k && !m.collapsed)).collect();
        self.series.enter = None;
        // started on the tile itself: one step from its place in file order (before: from the cover _02 ⌥→ went to _01);
        // past the stack's end the step leaves it (the next tile), at the end of the list it stays
        let from = e.from.and_then(|f| out.iter().position(|&r| self.rows[r].image == f));
        let pick = match from {
            Some(p) => {
                let q = p as isize + if e.forward { 1 } else { -1 };
                (q >= 0).then(|| out.get(q as usize)).flatten().map(|&r| self.rows[r].image).or(e.from)
            }
            None if e.forward => members.first().copied(),
            None => members.last().copied(),
        };
        if let Some(b) = pick {
            self.active = Some(b);
            self.selection.clear();
            self.nothing_selected = false;
            self.to_active = true;
        }
    }

    /// ↩ on a collapsed stack (the keyboard's double click of the filmstrip): it opens, the cover stays active.
    /// `false`: the active photo is no collapsed stack here – ↩ keeps its own meaning (open the single photo).
    pub fn enter_expand(&mut self) -> bool {
        let Some(a) = self.active else { return false };
        let collapsed = self.series.marks.get(&a).is_some_and(|m| m.collapsed && !m.held);
        if !collapsed || self.toggle_refused(a).is_some() {
            return false;
        }
        self.series_command(StackCmd::Toggle, a, &mut Vec::new());
        self.active = Some(a);
        true
    }

    /// S in Develop: open / close the stack of the active photo (as S in the grid).
    pub fn toggle_active_stack(&mut self) -> Vec<Action> {
        let mut actions = Vec::new();
        if let Some(a) = self.active {
            match self.toggle_refused(a) {
                Some(why) if self.series.of(a).is_some() => actions.push(Action::Status(why.to_string())),
                _ => self.series_command(StackCmd::Toggle, a, &mut actions),
            }
        }
        actions
    }

    /// A stack was opened or closed in the last moments: the filmstrip keeps it where it stands (taken once).
    pub fn take_strip_keep(&mut self) -> bool {
        self.series.strip_keep.take().is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(2))
    }

    /// The stack (id) a photo belongs to.
    pub fn stack_key(&self, image: i64) -> Option<i64> {
        self.series.of(image).map(|k| self.series.stacks[k].id)
    }

    /// The list is about to change (a filtering is pending).
    pub fn list_pending(&self) -> bool {
        self.refilter || self.series.enter.is_some()
    }

    /// Top entry of a filmstrip cell's context menu when the cell is too small for the number button: open / close
    /// its stack (named after the kind, with the key; greyed with the reason). Returns `true` when chosen.
    pub fn strip_toggle_menu(&self, ui: &mut egui::Ui, image: i64) -> bool {
        let Some(m) = self.series.marks.get(&image) else { return false };
        let s = &self.series.stacks[m.stack];
        let text = toggle_text(s.kind, m.collapsed);
        let why = if m.held { Some(crate::tr("Die verglichenen Serien bleiben aufgeklappt, solange der Vergleich offen ist")) } else { self.toggle_refused(image) };
        let key = if self.keys_reach(m.stack) { crate::shortcuts::display("stack_toggle") } else { String::new() };
        let chosen = lr::menu_item_why(ui, text, &key, why.is_none(), why.unwrap_or(""));
        ui.separator();
        chosen && why.is_none()
    }

    /// The tile that stands for `image`: itself, or the tile of its collapsed stack when it is hidden behind it
    /// (the active photo inside a collapsed stack lights up that tile).
    pub fn tile_for(&self, image: i64) -> i64 {
        // the half of a closed RAW+JPEG pair that is not shown: its pair's tile (library_pair_view.rs)
        let image = self.pair_tile(image);
        if self.series.marks.contains_key(&image) || self.index.get(&image).is_none() {
            return image;
        }
        let Some(k) = self.series.of(image) else { return image };
        self.series.marks.iter().find(|(_, m)| m.stack == k && m.collapsed).map_or(image, |(&b, _)| b)
    }


    /// Has [`Self::series_menu`] anything for this photo: is it in a stack, or one of several selected?
    pub(super) fn has_series_menu(&self, image: i64) -> bool {
        self.series.of(image).is_some() || self.selection.len() > 1 && self.selection.contains(&image)
    }

    pub(super) fn series_menu_title(&self, image: i64) -> &'static str {
        match self.series.of(image).map(|k| self.series.stacks[k].kind) {
            Some(StackKind::Bracket) => crate::tr("Reihe"),
            Some(StackKind::Series) => crate::tr("Serie"),
            Some(StackKind::Manual) | None => crate::tr("Stapel"),
        }
    }

    /// Context menu entries for a photo in a stack (and "bundle" for a selection). Returns the chosen command.
    pub(super) fn series_menu(&self, ui: &mut egui::Ui, image: i64) -> Option<StackCmd> {
        use crate::shortcuts::display;
        let mut chosen = None;
        let stack = self.series.of(image).map(|k| &self.series.stacks[k]);
        let several = self.selection.len() > 1 && self.selection.contains(&image);
        use crate::photo_menu_rows::Row;
        use lr::Icon;
        // `why`: greyed for this reason
        let mut item = |ui: &mut egui::Ui, c: StackCmd, sign: Icon, text: &str, key: String, why: Option<&str>| {
            if Row::new(sign, text).key_text(key).why(why.map(str::to_string)).show(ui) {
                chosen = Some(c);
            }
        };
        if let Some(s) = stack {
            let t = kind_texts(s.kind);
            let toggle = toggle_text(s.kind, self.series.marks.get(&image).is_some_and(|m| m.collapsed));
            // the keys act on the series of the active photo: named only when it is this one
            let reach = self.series.of(image).is_some_and(|k| self.keys_reach(k));
            let display = |id: &str| if reach { display(id) } else { String::new() };
            // nothing to fold where the view shows the photo alone (only it of the stack shown, or "Ähnliche Fotos" /
            // "Duplikate", which show every photo on its own): greyed with the reason
            let folded = self.series.marks.get(&image).is_some_and(|m| m.collapsed);
            item(ui, StackCmd::Toggle, if folded { Icon::ArrowsOutLineH } else { Icon::ArrowsInLineH }, toggle, display("stack_toggle"), self.toggle_refused(image));
            item(ui, StackCmd::Review, Icon::Images, t.review, display("stack_review"), None);
            item(ui, StackCmd::Cover, Icon::ImageSquare, crate::tr("Als Titelfoto"), display("stack_cover"), (s.top() == image).then(|| crate::tr("Ist schon das Titelfoto")));
            item(ui, StackCmd::TakeOut, Icon::Minus, t.take_out, String::new(), None);
            item(ui, StackCmd::Split, Icon::SplitH, t.split, String::new(), (s.images.first() == Some(&image)).then(|| crate::tr("Ist schon das erste Foto")));
            if s.ordered {
                item(ui, StackCmd::ResetOrder, Icon::ArrowCounterClockwise, crate::tr("Reihenfolge zurücksetzen"), String::new(), None);
            }
            item(ui, StackCmd::Dissolve, Icon::X, t.dissolve, display("stack_dissolve"), None);
            // "HDR zusammenfügen …" is the entry of the photo menu above (it takes the whole stack as sources)
        }
        if several {
            // a viewed folder: greyed with the reason (stacks live in the library)
            let refused = self.needs_library(&self.target());
            if Row::new(Icon::Stack, crate::tr("Als Stapel bündeln")).key("stack_group").unless(!refused, crate::tr(super::view_folder_guard::NEEDS_LIBRARY)).show(ui) {
                chosen = Some(StackCmd::Group);
            }
        }
        chosen
    }

    /// Keys of the grid for stacks (S, ⇧S, ⌘G, ⇧⌘G, N, ⌥ + rating key).
    pub(super) fn series_keys(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let Some(active) = self.active else { return };
        if crate::shortcuts::pressed(ctx, "stack_toggle") {
            self.series_command(StackCmd::Toggle, active, actions);
        }
        // ⇧S comes as a menu command (menu.rs), everywhere: `stack_menu_command(StackMenu::ToggleAll)`
        if crate::shortcuts::pressed(ctx, "stack_group") {
            self.series_command(StackCmd::Group, active, actions);
        }
        if crate::shortcuts::pressed(ctx, "stack_cover") {
            let a = self.stack_menu_command(StackMenu::Cover);
            actions.extend(a);
        }
        if crate::shortcuts::pressed(ctx, "stack_dissolve") {
            self.series_command(StackCmd::Dissolve, active, actions);
        }
        if crate::shortcuts::pressed(ctx, "stack_review") {
            match review_scope(&self.target(), |b| self.series.of(b), |k| self.series.stacks[k].images.iter().filter(|b| !self.folded_jpeg(**b)).count()) {
                // several photos selected: N compares them, as the button "Vergleichen" does (its tooltip names N)
                ReviewScope::Selection => self.request_compare(None, None),
                ReviewScope::Series => self.series_command(StackCmd::Review, active, actions),
            }
        }
        // ⌥ + P/X/U/0–9: the whole series of the target photos
        let change = if crate::shortcuts::pressed(ctx, "stack_pick") {
            Some((None, Some(1), None))
        } else if crate::shortcuts::pressed(ctx, "stack_reject") {
            Some((None, Some(-1), None))
        } else if crate::shortcuts::pressed(ctx, "stack_unflag") {
            Some((None, Some(0), None))
        } else if let Some(n) = crate::shortcuts::which(ctx, "stack_stars") {
            Some((Some(n as u8), None, None))
        } else {
            crate::shortcuts::which(ctx, "stack_label").map(|n| (None, None, Some(n as u8 + 1)))
        };
        if let Some((s, f, l)) = change {
            let mut target: Vec<i64> = Vec::new();
            for b in self.target() {
                match self.series.of(b) {
                    Some(k) => target.extend(self.series.stacks[k].images.iter().copied()),
                    None => target.push(b),
                }
            }
            target.sort_unstable();
            target.dedup();
            let new = self.rate_images(&target, s, f, l);
            if !new.is_empty() {
                actions.push(Action::Status(crate::trf!("Ganze Serie bewertet ({n} Fotos)", n = new.len())));
                actions.push(Action::Rated(new));
            }
        }
    }

    /// Why expanding or collapsing the stack of `image` does nothing in this view (`None`: it does something).
    fn toggle_refused(&self, image: i64) -> Option<&'static str> {
        let k = self.series.of(image)?;
        if self.series.marks.values().any(|m| m.stack == k) {
            return None;
        }
        Some(if matches!(self.source, Source::Similar(_) | Source::Duplicates) {
            crate::tr("Diese Ansicht zeigt jedes Foto einzeln")
        } else {
            crate::tr("Nur dieses Foto davon ist in der Ansicht sichtbar")
        })
    }

    /// ⇧S and the button "all series": collapse all stacks when every shown one is open, else open all (mixed or all
    /// collapsed: a click opens them all). The button shows the same state ([`Self::series_all`]).
    pub(super) fn series_toggle_all(&mut self) {
        let collapse = self.series_all() == SeriesAll::Collapse;
        self.series.peek = None;
        self.series.strip_keep = Some(sysdirs::clock::Instant::now());
        if self.source == Source::Series {
            // only this view's own state: the stacks it shows
            let shown: Vec<i64> = self.series.marks.values().map(|m| self.series.stacks[m.stack].id).collect();
            if collapse {
                self.series.view_open.clear();
            } else {
                self.series.view_open.extend(shown);
            }
        } else {
            for s in self.series.stacks.iter_mut() {
                s.collapsed = collapse;
            }
        }
        // collapsing: the active photo's stack keeps one tile, its cover becomes the active photo (as S does)
        if collapse && self.compare.is_none() {
            if let Some(k) = self.active.and_then(|a| self.series.of(a)) {
                self.active = Some(self.series.stacks[k].top());
            }
        }
        self.refilter = true;
        // the active photo stays in view (the grid grows or shrinks above it)
        self.to_active = true;
        if self.source != Source::Series {
            self.store_all_collapsed(collapse);
        }
    }

    /// What the button "all series" offers in the current view (grid row and filmstrip header).
    pub fn series_all(&self) -> SeriesAll {
        all_state(self.series.marks.values())
    }

    /// The button "all series" was clicked (grid row or filmstrip header): as ⇧S; nothing without stacks in the view.
    pub fn series_all_click(&mut self) {
        if matches!(self.series_all(), SeriesAll::Expand | SeriesAll::Collapse) {
            self.series_toggle_all();
        }
    }

    /// Run a stack command for a photo (the selection for "bundle").
    pub(super) fn series_command(&mut self, cmd: StackCmd, image: i64, actions: &mut Vec<Action>) {
        let k = self.series.of(image);
        match cmd {
            StackCmd::Toggle => {
                let Some(k) = k else { return };
                // the stack has no tile in this view (only this photo of it shown): nothing to fold, its state stays
                if !self.series.marks.values().any(|m| m.stack == k) {
                    return;
                }
                let now_collapsed = self.series.marks.values().any(|m| m.stack == k && m.collapsed);
                // a stack opened by ⌥←/→ becomes an ordinary one (its state is written now)
                self.series.peek = None;
                self.series.strip_keep = Some(sysdirs::clock::Instant::now());
                let (id, c, top) = (self.series.stacks[k].id, !now_collapsed, self.series.stacks[k].top());
                // collapsing: the tile left is the cover – it becomes the active photo, but only when the active photo
                // was in this stack (before: closing another series by its number made its cover active)
                if c && self.active.is_some_and(|a| self.series.of(a) == Some(k)) {
                    self.active = Some(top);
                }
                self.refilter = true;
                self.set_shown_collapsed(vec![id], c);
            }
            // the series as a whole into the comparison (a selection without a series: the selection)
            StackCmd::Review => self.request_compare(k.map(|k| self.series.stacks[k].id), None),
            StackCmd::Group => {
                let mut sel: Vec<i64> = self.target();
                // stacks live in the library: photos of a viewed folder are refused with the reason
                if let Some(t) = self.refuse_viewed(&sel) {
                    actions.push(Action::Status(t));
                    return;
                }
                // the photos of collapsed stacks in the selection come along
                let extra: Vec<i64> = sel.iter().filter(|b| self.series.marks.get(b).is_some_and(|m| m.collapsed)).filter_map(|b| self.series.of(*b)).flat_map(|k| self.series.stacks[k].images.clone()).collect();
                sel.extend(extra);
                // originals only (virtual copies follow their original)
                sel.retain(|b| self.index.get(b).is_some_and(|&i| self.rows[i].copy.is_none()));
                sel.sort_unstable();
                sel.dedup();
                if sel.len() < 2 {
                    actions.push(Action::Status(crate::tr("Zum Bündeln mindestens zwei Fotos auswählen").into()));
                    return;
                }
                let cover = if sel.contains(&image) { image } else { sel[0] };
                // capture order behind the cover
                sel.sort_by_key(|b| self.moment_of(b));
                let n = sel.len();
                self.series_change(move |db| ser::create(db, &sel, cover).map(|(c, _)| c), crate::trf!("Stapel aus {n} Fotos", n = n));
            }
            StackCmd::Dissolve => {
                let Some(k) = k else { return };
                let id = self.series.stacks[k].id;
                let label = kind_texts(self.series.stacks[k].kind).dissolve.to_string();
                self.series_change(move |db| ser::dissolve(db, id), label);
            }
            StackCmd::ResetOrder => {
                if let Some(k) = k.filter(|&k| self.series.stacks[k].ordered) {
                    self.series_order_reset(k);
                }
            }
            StackCmd::Cover => {
                let Some(k) = k else { return };
                // already on top (also a second key press before the write came back): nothing to change, no ⌘Z step
                if self.series.stacks[k].top() == image {
                    actions.push(Action::Status(crate::tr("Ist schon das Titelfoto").into()));
                    return;
                }
                let id = self.series.stacks[k].id;
                self.series.stacks[k].cover = Some(image);
                self.refilter = true;
                self.series_change(move |db| ser::set_cover(db, id, image), crate::tr("Als Titelfoto").to_string());
            }
            StackCmd::TakeOut => {
                self.series_change(move |db| ser::take_out(db, image)?.ok_or_else(|| crate::tr("Das Foto liegt in keinem Stapel").to_string()), k.map_or(crate::tr("Aus Serie nehmen"), |k| kind_texts(self.series.stacks[k].kind).take_out).to_string());
            }
            StackCmd::Split => {
                self.series_change(move |db| ser::split_at(db, image)?.ok_or_else(|| crate::tr("Hier lässt sich nicht teilen").to_string()), crate::tr("Serie teilen").to_string());
            }
        }
    }

    /// Open or close stacks `ids` as the view shows them: in the view "Serien" only there (in memory), elsewhere the
    /// stored state (written in the background).
    pub(super) fn set_shown_collapsed(&mut self, ids: Vec<i64>, collapsed: bool) {
        if self.source == Source::Series {
            for id in ids {
                if collapsed {
                    self.series.view_open.remove(&id);
                } else {
                    self.series.view_open.insert(id);
                }
            }
            return;
        }
        for s in self.series.stacks.iter_mut().filter(|s| ids.contains(&s.id)) {
            s.collapsed = collapsed;
        }
        self.store_collapsed(ids, collapsed);
    }

    /// Store the open / closed state of stacks `ids` in the background (the state in memory is set already). A load of
    /// the stacks that read the database before the write cannot turn it back ([`SeriesView::adopt`]).
    pub(super) fn store_collapsed(&mut self, ids: Vec<i64>, collapsed: bool) {
        let token = self.series.write_started(&ids, collapsed);
        let started = self.in_background(move |db| ids.iter().try_for_each(|&id| ser::set_collapsed(db, id, collapsed)), move |b, _, r| b.series.write_done(token, r.is_ok()));
        if !started {
            self.series.write_done(token, true);
        }
    }

    /// Store one open / closed state for every stack (⇧S, test aid), as [`Self::store_collapsed`].
    fn store_all_collapsed(&mut self, collapsed: bool) {
        let ids: Vec<i64> = self.series.stacks.iter().map(|s| s.id).collect();
        let token = self.series.write_started(&ids, collapsed);
        let started = self.in_background(move |db| ser::set_all_collapsed(db, collapsed), move |b, _, r| b.series.write_done(token, r.is_ok()));
        if !started {
            self.series.write_done(token, true);
        }
    }

    /// A change of stacks in the background: ⌘Z takes it back, the grid reads the stacks again.
    /// "Serien automatisch erkennen" was switched off and "Auflösen" answered (`series_off.rs`): the automatic series
    /// nobody touched go, as one ⌘Z step.
    pub(super) fn series_off_frame(&mut self) {
        if !crate::series_off::take_dissolve() {
            return;
        }
        self.in_background(ser::dissolve_untouched, |b, actions, r| match r {
            Ok((change, n)) => {
                let label = crate::series_off::done_label(n);
                b.manage.push(library_manage::Undo::Stack { label: label.clone(), change });
                b.refilter = true;
                crate::series_job::changed();
                actions.push(Action::Status(label));
            }
            Err(e) => actions.push(Action::Status(crate::trf!("Stapel nicht geändert: {e}", e = e))),
        });
    }

    pub(super) fn series_change(&mut self, work: impl FnOnce(&Db) -> Result<ser::Change, String> + Send + 'static, label: String) {
        self.in_background(work, move |b, actions, r| match r {
            Ok(change) => {
                b.manage.push(library_manage::Undo::Stack { label: label.clone(), change });
                crate::series_job::changed();
            }
            Err(e) => actions.push(Action::Status(crate::trf!("Stapel nicht geändert: {e}", e = e))),
        });
    }

    /// Before an export, delete, move or paste: does the target hold collapsed stacks with hidden photos? Then ask once
    /// (`true`: the question is open, the caller stops; the answer repeats the action).
    pub fn series_ask_scope(&mut self, kind: ScopeKind) -> bool {
        if std::mem::take(&mut self.series.answered) {
            return false;
        }
        let mut hidden = Vec::new();
        let mut stacks = Vec::new();
        for b in self.target() {
            let Some(m) = self.series.marks.get(&b).filter(|m| m.collapsed) else { continue };
            let s = &self.series.stacks[m.stack];
            stacks.push(s.id);
            // a folded camera JPEG comes along with its RAW (as everywhere with RAW+JPEG stacks)
            hidden.extend(s.images.iter().copied().filter(|&i| i != b && !self.folded_jpeg(i)));
        }
        if hidden.is_empty() {
            return false;
        }
        self.series.ask = Some(ScopeAsk { kind, hidden, stacks });
        true
    }

    /// The question "only the top photo / the whole series".
    pub(super) fn series_dialogs(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let Some(ask) = &self.series.ask else { return };
        let n_top = self.target().len();
        let n_all = n_top + ask.hidden.len();
        let what = match ask.kind {
            ScopeKind::Export => crate::tr("Exportieren"),
            ScopeKind::Delete => crate::tr("In den Papierkorb"),
            ScopeKind::Move => crate::tr("Verschieben"),
            ScopeKind::Copy => crate::tr("Kopieren"),
            ScopeKind::PasteSettings => crate::tr("Einstellungen einfügen"),
            ScopeKind::PasteMetadata => crate::tr("Metadaten einfügen"),
        };
        let all = crate::trf!("Ganze Serie ({n} Fotos)", n = n_all);
        let mut only_top = false;
        let a = crate::dialog::show(
            ctx,
            "stapel-umfang",
            &crate::trf!("{a}: nur oberstes Foto oder ganze Serie?", a = what),
            440.0,
            |ui| {
                crate::dialog::text(ui, &crate::trf!("Die Auswahl enthält zugeklappte Serien oder Stapel mit {n} weiteren Fotos.", n = ask.hidden.len()));
                ui.add_space(4.0);
                let label = if n_top == 1 { crate::tr("Nur oberstes Foto").to_string() } else { crate::trf!("Nur oberste Fotos ({n})", n = n_top) };
                if ui.add(egui::Button::new(label).corner_radius(0.0)).clicked() {
                    only_top = true;
                }
            },
            crate::dialog::Buttons::confirm(&all, true),
        );
        let kind = ask.kind;
        let action = |actions: &mut Vec<Action>, b: &mut LibraryView| match kind {
            ScopeKind::Export => actions.push(Action::Export),
            ScopeKind::Delete => actions.push(Action::Delete),
            ScopeKind::Move => b.menu_move(ctx),
            ScopeKind::Copy => b.menu_copy(ctx),
            ScopeKind::PasteSettings => actions.push(Action::PasteSettings),
            ScopeKind::PasteMetadata => {
                // pasted right here: nothing asks again
                b.series.answered = false;
                if let Some(t) = b.paste_metadata(b.target()) {
                    actions.push(Action::Status(t));
                }
            }
        };
        if only_top {
            self.series.ask = None;
            self.series.answered = true;
            action(actions, self);
        } else if a == crate::dialog::Answer::Primary {
            let ask = self.series.ask.take().unwrap();
            // open the stacks and select all their photos: the action then sees every one of them
            if self.source == Source::Series {
                self.series.view_open.extend(ask.stacks.iter().copied());
            }
            for s in self.series.stacks.iter_mut().filter(|s| ask.stacks.contains(&s.id)) {
                s.collapsed = false;
            }
            for b in self.target() {
                self.selection.insert(b);
            }
            // a pair behind the series is selected as the grid shows it (its shown version, an opened one with both
            // halves): the action then takes the whole pair
            let tiles = self.pair_tiles(&ask.hidden);
            self.selection.extend(tiles);
            self.nothing_selected = false;
            self.refilter = true;
            self.apply_filter();
            self.store_collapsed(ask.stacks.clone(), false);
            self.series.answered = true;
            action(actions, self);
        } else if a == crate::dialog::Answer::Cancel {
            self.series.ask = None;
        }
    }

    /// Left panel: row "Serien", as high as every row of the catalog. Its number column says what is there or going
    /// on: "3 offen" (series not reviewed yet), while the detection runs or before it found any "sucht 19/27",
    /// "wartet", "keine", "aus"; the details in the tooltip. No line of its own below it (found in 1.5.0-test.6:
    /// the empty line looked like a gap).
    pub(super) fn series_row(&mut self, ui: &mut egui::Ui) {
        let open = self.series.open_count();
        let text = crate::tr("Serien");
        let empty = self.series.stacks.is_empty();
        let now = crate::series_job::row_state();
        let st = crate::series_job::empty_state(now.enabled, now.shown, now.passed, now.low_power);
        let searching = now.shown != crate::series_job::Shown::Hidden;
        // with series: always the review backlog (the search's progress is in the title bar), so the number never
        // swaps with "sucht …" between the passes
        let mut right = series_row_count(empty, open, &st.count);
        // a narrow column has no room for the word beside the name: the number alone, the tooltip says what it counts
        let width = |t: &str, font: egui::FontId| ui.painter().layout_no_wrap(t.to_string(), font, Color32::WHITE).size().x;
        let taken = 28.0 + width(text, egui::TextStyle::Body.resolve(ui.style())) + 8.0;
        if open > 0 && right.as_deref().is_some_and(|t| taken + width(t, egui::FontId::proportional(lr::UI_SIZE)) + 8.0 > ui.available_width()) {
            right = Some(thousands(open));
        }
        let (click, _, resp) = Self::list_row_icon(ui, Some(lr::Icon::CopySimple), text, right, self.source_marked(&Source::Series), 0, None, empty);
        if empty || searching {
            let mut tip = [st.title.as_str(), st.line.as_str()].iter().filter(|t| !t.is_empty()).copied().collect::<Vec<_>>().join(" · ");
            if !empty {
                tip = format!("{}\n{tip}", crate::tr("Alle Serien und Stapel, je eine Kachel; ungesichtete zuerst"));
            }
            lr::hover_tip(ui, &resp, &tip);
        } else if open > 0 {
            let tip = format!(
                "{}\n{}",
                crate::tr("Alle Serien und Stapel, je eine Kachel; ungesichtete zuerst"),
                crate::trf!("{n} Serien sind fertig erkannt und warten nur auf deine Sichtung (Foto → Serie sichten). Die Zahl sinkt mit jeder gesichteten Serie.", n = thousands(open))
            );
            lr::hover_tip(ui, &resp, &tip);
        } else {
            lr::hover_tip(ui, &resp, crate::tr("Alle Serien und Stapel, je eine Kachel; ungesichtete zuerst"));
        }
        // the search runs: the line follows it
        if crate::series_job::display_active() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        }
        if click {
            self.enter_special_source();
            self.series.view_open.clear();
            self.source = Source::Series;
            self.source_ids = None;
            self.loupe = false;
            self.refilter = true;
            self.want_grid(true);
        }
    }

    /// Middle of the grid for the source "Serien" while there are none: the state of the detection and the ways in.
    pub(super) fn series_empty(&mut self, ui: &mut egui::Ui) {
        let now = crate::series_job::row_state();
        let st = crate::series_job::empty_state(now.enabled, now.shown, now.passed, now.low_power);
        ui.add_space(36.0);
        ui.vertical_centered(|ui| {
            // title and at most one line of state; what series are is in the card "?" next to the title
            let title = ui.label(egui::RichText::new(&st.title).size(16.0).color(lr::TEXT()));
            let id = ui.id().with("series-empty-help");
            crate::help::question_mark(ui, egui::pos2(title.rect.right() + 14.0, title.rect.center().y), id, true, "Serien", "", &crate::help::SERIES_VIEW, &crate::series_job::help_controls());
            if !st.line.is_empty() {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(&st.line).color(lr::TEXT_DIM()));
            }
        });
        if crate::series_job::display_active() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    /// Commands from the menu bar (Foto → Serie sichten, Als Stapel bündeln, Stapel auflösen, Serien auf-/zuklappen)
    /// for the active photo or the selection.
    pub fn stack_menu_command(&mut self, cmd: StackMenu) -> Vec<Action> {
        let mut actions = Vec::new();
        if cmd == StackMenu::AcceptAll {
            self.series_accept_request(&mut actions);
            return actions;
        }
        if cmd == StackMenu::ToggleAll {
            // as the button: what it does, or why it does nothing here (the reason of the greyed button)
            match self.series_all() {
                _ if self.series.stacks.is_empty() => actions.push(Action::Status(crate::tr("Noch keine Serien oder Stapel").into())),
                SeriesAll::Expand | SeriesAll::Collapse => self.series_toggle_all(),
                other => actions.push(Action::Status(other.look().1)),
            }
            return actions;
        }
        let Some(active) = self.active.or_else(|| self.target().first().copied()) else {
            actions.push(Action::Status(crate::tr("Erst ein Foto auswählen").into()));
            return actions;
        };
        match cmd {
            StackMenu::Review => self.series_command(StackCmd::Review, active, &mut actions),
            StackMenu::Group => self.series_command(StackCmd::Group, active, &mut actions),
            StackMenu::Dissolve | StackMenu::Cover if self.series.of(active).is_none() => actions.push(Action::Status(crate::tr("Das Foto liegt in keiner Serie und keinem Stapel").into())),
            StackMenu::Dissolve => self.series_command(StackCmd::Dissolve, active, &mut actions),
            StackMenu::Cover => self.series_command(StackCmd::Cover, active, &mut actions),
            StackMenu::ToggleAll | StackMenu::AcceptAll => {}
        }
        actions
    }
}

/// Stack commands of the menu bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackMenu {
    Review,
    Group,
    Dissolve,
    /// the active photo becomes the cover of its series or stack (⌥T)
    Cover,
    ToggleAll,
    /// "Alle offenen Serien übernehmen …" (library_series_accept.rs)
    AcceptAll,
}

impl LibraryView {
    /// Test aid `GRAINEO_SERIES_TEST` (only with `GRAINEO_DATA_DIR`), once the stacks are there:
    /// `collapse` / `expand` (all stacks collapsed / expanded), `source` (source "Serien"), `review[:light|:duel]` (review of the first series).
    fn series_test(&mut self) {
        if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
            return;
        }
        let Ok(spec) = engine::env::var("GRAINEO_SERIES_TEST") else { return };
        for part in spec.split(';') {
            match part.trim() {
                // stored like a click (a reload keeps it)
                "collapse" | "expand" => {
                    let collapsed = part.trim() == "collapse";
                    self.series.peek = None;
                    for s in self.series.stacks.iter_mut() {
                        s.collapsed = collapsed;
                    }
                    self.store_all_collapsed(collapsed);
                }
                "source" => {
                    self.enter_special_source();
                    self.source = Source::Series;
                }
                p if p.starts_with("review") => {
                    self.compare_test_open(p.strip_prefix("review:").unwrap_or(""));
                }
                // "compare=11+15+12": these photos (image ids) selected and compared, 3 s after the stacks are there
                // (the start restores the last active photo meanwhile)
                p if ["expand@", "accept@", "acceptgo@", "best@", "finish@"].iter().any(|k| p.starts_with(k)) => {
                    if let Some((step, s)) = p.split_once('@').and_then(|(a, b)| Some((a.to_string(), b.parse::<f64>().ok()?))) {
                        self.series.test_steps.push((sysdirs::clock::Instant::now() + std::time::Duration::from_secs_f64(s), step));
                    }
                }
                p if p.starts_with("compare=") => {
                    let ids: Vec<i64> = p["compare=".len()..].split('+').filter_map(|t| t.trim().parse().ok()).collect();
                    self.series.test_compare = Some((sysdirs::clock::Instant::now(), ids));
                }
                _ => {}
            }
        }
        self.refilter = true;
    }
}

impl LibraryView {
    /// Test aid `GRAINEO_SERIES_TEST=view` (only with `GRAINEO_DATA_DIR`): the source "Serien" right after the first
    /// load, also while there are no series yet (the user watching the search: measurements of its priority).
    fn series_test_view(&mut self) {
        static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if DONE.load(std::sync::atomic::Ordering::Relaxed) || self.first_loading() || self.rows.is_empty() || engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
            return;
        }
        DONE.store(true, std::sync::atomic::Ordering::Relaxed);
        if engine::env::var("GRAINEO_SERIES_TEST").is_ok_and(|v| v.split(';').any(|p| p.trim() == "view")) {
            self.enter_special_source();
            self.source = Source::Series;
            self.refilter = true;
            engine::log("series test: view \"Serien\" opened");
        }
    }

    /// Due steps of the test aid (see [`SeriesView::test_steps`]); they act as the button or the number would.
    fn series_test_steps(&mut self) {
        let now = sysdirs::clock::Instant::now();
        let due: Vec<String> = self.series.test_steps.iter().filter(|(t, _)| *t <= now).map(|(_, s)| s.clone()).collect();
        if due.is_empty() {
            return;
        }
        self.series.test_steps.retain(|(t, _)| *t > now);
        for step in due {
            match step.as_str() {
                "expand" => {
                    // the first tile shown (grid order)
                    if let Some(b) = self.visible.iter().map(|&i| self.rows[i].image).find(|b| self.series.marks.get(b).is_some_and(|m| m.collapsed)) {
                        self.active = Some(b);
                        self.series_command(StackCmd::Toggle, b, &mut Vec::new());
                        let ids: Vec<i64> = self.series.stacks.iter().map(|s| s.id).collect();
                        engine::log(&format!("series test: expanded the series of {b} (open {:?}, stacks {ids:?})", self.series.view_open));
                        self.series.test_steps.push((now + std::time::Duration::from_secs(3), "report".into()));
                    }
                }
                "report" => {
                    let ids: Vec<i64> = self.series.stacks.iter().map(|s| s.id).collect();
                    let open = self.series.marks.values().filter(|m| !m.collapsed).count();
                    engine::log(&format!("series test: open {:?}, stacks {ids:?}, {open} open tiles, source {:?}", self.series.view_open, self.source == Source::Series));
                }
                "accept" => {
                    self.series_accept_request(&mut Vec::new());
                    engine::log("series test: asked to accept the open series");
                }
                // in the comparison: "best" chooses its last photo as ↩ would, "finish" is ⌘↩ (the button "Weiter");
                // the series' cover and state are logged 3 s later
                "best" | "finish" => {
                    let Some(c) = self.compare.as_mut() else { continue };
                    let (id, last, suggestion) = (c.stack, c.images.last().copied(), c.suggestion.best.and_then(|i| c.images.get(i).copied()));
                    match step.as_str() {
                        "best" => c.pending.extend(last.map(crate::photo_compare::Cmd::Best)),
                        _ => c.pending.push(crate::photo_compare::Cmd::Finish),
                    }
                    engine::log(&format!("series test: {step} in the comparison of stack {id:?} (last photo {last:?}, suggestion {suggestion:?})"));
                    if let Some(id) = id {
                        self.series.test_steps.push((now + std::time::Duration::from_secs(3), format!("cover:{id}")));
                    }
                }
                p if p.starts_with("cover:") => {
                    let id: i64 = p["cover:".len()..].parse().unwrap_or(0);
                    let s = self.series.stacks.iter().find(|s| s.id == id);
                    engine::log(&format!("series test: stack {id} cover {:?} by user {:?} reviewed {:?}", s.map(|s| s.top()), s.map(|s| s.cover_by_user), s.map(|s| s.reviewed.is_some())));
                }
                _ => {
                    let ids: Vec<i64> = self.open_series_shown().into_iter().map(|k| self.series.stacks[k].id).collect();
                    engine::log(&format!("series test: accepting {} open series", ids.len()));
                    self.series.accept_ask = None;
                    self.series_accept(ids);
                }
            }
        }
    }
}

/// State of the button "all series and stacks expand / collapse".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeriesAll {
    /// no series or stack among the shown photos: greyed with the reason
    None,
    /// at least one shown stack is collapsed: a click expands all
    Expand,
    /// every shown stack is expanded: a click collapses all
    Collapse,
    /// the only stacks shown are held open by the comparison (their photos are compared): greyed with the reason
    Held,
}

/// Number column of the row "Serien": the state of the detection while there are no series yet, otherwise the series
/// not reviewed yet ("3 ungesichtet"), else nothing.
fn series_row_count(empty: bool, open: usize, state: &str) -> Option<String> {
    if empty {
        Some(state.to_string())
    } else {
        // "ungesichtet", not "offen": in English "pending" read as a job queue that never moved (tester feedback 1.7.0,
        // 1526 series): the number is the review backlog and only shrinks when the user reviews a series
        (open > 0).then(|| crate::trf!("{n} ungesichtet", n = thousands(open)))
    }
}

/// The stack number of a filmstrip cell ([`LibraryView::strip_mark`]).
pub struct StripMark {
    pub text: String,
    pub tip: String,
    /// a click acts (otherwise greyed, the tooltip says why)
    pub usable: bool,
    /// the cover of an expanded stack: its symbol stands before the number
    pub cover: bool,
}

/// Room the cover symbol takes in a stack badge (glyph and gap to the number).
const COVER_MARK_W: f32 = 13.0;

/// Cover symbol of a stack badge, its ink starting at `left`.
fn paint_cover(p: &egui::Painter, left: f32, cy: f32, color: Color32) {
    crate::lr::paint_icon_flush_left(p, left, cy, 10.5, crate::lr::Icon::Image, color);
}

/// Rectangle of the stack number on a filmstrip cell, its bottom right corner at `corner`; `button`: at least 18 pt
/// high (a click area).
pub fn strip_number_rect(p: &egui::Painter, corner: egui::Pos2, m: &StripMark, button: bool) -> egui::Rect {
    let g = p.layout_no_wrap(m.text.clone(), egui::FontId::proportional(9.5), crate::lr::gray(0xe8));
    let h = if button { 18.0 } else { g.size().y + 2.0 };
    let cover_w = if m.cover { COVER_MARK_W } else { 0.0 };
    egui::Rect::from_min_max(corner - egui::vec2(g.size().x + 8.0 + cover_w, h), corner)
}

/// Stack number on a filmstrip cell in `r` (small, on a dark ground); `hot`: under the pointer (a button), `dim`: greyed.
pub fn paint_strip_number(p: &egui::Painter, r: egui::Rect, m: &StripMark, hot: bool, dim: bool) {
    // 1.7: like the badges of the grid cards (`PANEL_FLOAT`, text `TEXT_STRONG`) – in every theme legible on the photo
    // (the fixed black plaque carried the theme's dark text in Light)
    let col = if dim { crate::lr::TEXT_DIM() } else { crate::lr::TEXT_STRONG() };
    let g = p.layout_no_wrap(m.text.clone(), egui::FontId::proportional(9.5), col);
    p.rect_filled(r, 2.0, if hot { crate::lr::HOVER_FILL() } else { crate::lr::PANEL_FLOAT() });
    if hot {
        p.rect_stroke(r, 2.0, egui::Stroke::new(1.0, crate::lr::FIELD_STROKE()), egui::StrokeKind::Inside);
    }
    let mut x = r.left() + 4.0;
    if m.cover {
        paint_cover(p, x, r.center().y, col);
        x += COVER_MARK_W;
    }
    p.galley(egui::pos2(x, r.center().y - g.size().y / 2.0), g, col);
}

/// State from the marks of the shown photos.
/// Stacks held open by the comparison do not count: the button cannot fold them (a click that changed nothing on
/// screen would be a silent button).
fn all_state<'a>(marks: impl IntoIterator<Item = &'a Mark>) -> SeriesAll {
    let (mut any, mut held) = (false, false);
    for m in marks {
        if m.held {
            held = true;
            continue;
        }
        if m.collapsed {
            return SeriesAll::Expand;
        }
        any = true;
    }
    match (any, held) {
        (true, _) => SeriesAll::Collapse,
        (false, true) => SeriesAll::Held,
        (false, false) => SeriesAll::None,
    }
}

impl SeriesAll {
    /// Symbol (what a click does: spread out / draw together) and tooltip; `false`: greyed.
    fn look(self) -> (lr::Icon, String, bool) {
        match self {
            SeriesAll::None => (lr::Icon::ArrowsOutLineH, crate::tr("Keine Serien oder Stapel in dieser Ansicht").to_string(), false),
            SeriesAll::Expand => (lr::Icon::ArrowsOutLineH, lr::with_shortcut("Alle Serien aufklappen", "stack_toggle_all"), true),
            SeriesAll::Collapse => (lr::Icon::ArrowsInLineH, lr::with_shortcut("Alle Serien zuklappen", "stack_toggle_all"), true),
            SeriesAll::Held => (lr::Icon::ArrowsInLineH, crate::tr("Die verglichenen Serien bleiben aufgeklappt, solange der Vergleich offen ist").to_string(), false),
        }
    }
}

/// The button "all series" (one symbol cell of `w` × `h` on the ground of the button groups, always in its place).
/// Greyed, it says why in the tooltip and ignores clicks. Returns: clicked while usable.
pub fn series_all_button(ui: &mut egui::Ui, state: SeriesAll, w: f32, h: f32) -> bool {
    let (icon, tip, usable) = state.look();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::click());
    let hot = usable && resp.hovered();
    let p = ui.painter();
    // 1.7: a plain icon button of the bottom bar (hover fill, no group surface)
    if hot {
        p.rect_filled(rect, lr::RADIUS_INNER, lr::HOVER_FILL());
    }
    let color = if !usable { lr::DIMMED() } else if hot { crate::lr::TEXT_STRONG() } else { lr::TEXT_DIM() };
    lr::paint_icon(p, egui::Rect::from_center_size(rect.center(), egui::vec2(15.0, 15.0)), icon, color);
    lr::hover_tip(ui, &resp, &tip);
    usable && resp.clicked()
}

/// The expanded stack the active photo belongs to (index into `SeriesView::stacks`): its members are marked in the
/// grid (brighter bracket line and number), the numbers of the other stacks are dimmed.
fn open_stack(marks: &HashMap<i64, Mark>, active: Option<i64>) -> Option<usize> {
    active.and_then(|a| marks.get(&a)).filter(|m| !m.collapsed).map(|m| m.stack)
}

/// How the stack marks of a tile are drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
struct MarkLook {
    /// bracket line below expanded stacks: colour, width, height of the end marks
    bracket: Color32,
    width: f32,
    tick: f32,
    /// number field: text and ground
    text: Color32,
    ground: Color32,
}

/// Look of a tile's stack marks: members of the open stack of the active photo bright (bracket and number, no gold,
/// no ground behind the tile), the numbers of other stacks dimmed while such a stack is open; else as before.
fn mark_look(m: &Mark, open: Option<usize>) -> MarkLook {
    let normal = MarkLook {
        bracket: crate::lr::gray(0x6a),
        width: 1.0,
        tick: 4.0,
        text: crate::lr::gray(if m.collapsed { 0xf0 } else { 0xc0 }),
        // dark enough to read on a nearly white photo (before: "6/6" on an overexposed frame)
        ground: Color32::from_black_alpha(215),
    };
    match open {
        Some(k) if k == m.stack => MarkLook { bracket: crate::lr::gray(0xd0), width: 1.5, tick: 7.0, text: crate::lr::gray(0xf8), ground: Color32::from_black_alpha(235), ..normal },
        // other stacks while one is open: dimmed text, the ground stays dark (readable on bright photos)
        Some(_) => MarkLook { text: crate::lr::gray(0xa0), ground: Color32::from_black_alpha(200), ..normal },
        None => normal,
    }
}

/// What a click on the number field of a tile does. The view "Serien" shows every series as one tile on purpose
/// (its tiles stay collapsed whatever the series' own state, see `collapsed`): expanding would change nothing there,
/// so the click opens the series in the comparison; elsewhere it expands or collapses the series in place.

/// What N compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReviewScope {
    /// the series of the active photo as a whole (or the selection when the photo is in none)
    Series,
    /// the selected photos
    Selection,
}

/// N: one photo opens its series as a whole (as "Serie auswählen und vergleichen"), and so does a selection that is
/// exactly one whole series; any other selection of several photos is compared as it is – the series of the active
/// photo must not replace it (the button "Vergleichen" names N in its tooltip).
fn review_scope(target: &[i64], series_of: impl Fn(i64) -> Option<usize>, series_len: impl Fn(usize) -> usize) -> ReviewScope {
    match target.split_first() {
        Some((&first, rest)) if !rest.is_empty() => match series_of(first) {
            Some(k) if rest.iter().all(|&b| series_of(b) == Some(k)) && target.len() >= series_len(k) => ReviewScope::Series,
            _ => ReviewScope::Selection,
        },
        _ => ReviewScope::Series,
    }
}

/// Text of the stack number on a tile: collapsed "7" or "3 von 7" (shown of all pictures), expanded "2/3" (place among
/// the shown pictures of the stack, so the numbers run without gaps).
fn tile_number(m: &Mark) -> String {
    if m.collapsed {
        // how many: "7", filtered "3 von 7" (not "3/7", which reads as a place like the numbers of an open stack)
        if m.shown < m.total { crate::trf!("{a} von {b}", a = m.shown, b = m.total) } else { m.total.to_string() }
    } else if m.pos == 0 {
        m.shown.to_string()
    } else {
        format!("{}/{}", m.pos, m.shown)
    }
}

/// Small symbol of the kind: two rectangles (series), a step (exposure bracket), three sheets (own stack).
fn paint_kind(p: &egui::Painter, c: egui::Pos2, s: &Stack) {
    let w = egui::Stroke::new(1.0, crate::lr::gray(0xd0));
    match s.kind {
        StackKind::Series => {
            p.rect_stroke(egui::Rect::from_center_size(c + egui::vec2(-1.0, 1.0), egui::vec2(6.0, 5.0)), 0.0, w, egui::StrokeKind::Inside);
            p.rect_stroke(egui::Rect::from_center_size(c + egui::vec2(1.5, -1.5), egui::vec2(6.0, 5.0)), 0.0, w, egui::StrokeKind::Inside);
        }
        StackKind::Bracket => {
            let pts = vec![c + egui::vec2(-4.0, 3.0), c + egui::vec2(-1.5, 3.0), c + egui::vec2(-1.5, 0.0), c + egui::vec2(1.5, 0.0), c + egui::vec2(1.5, -3.0), c + egui::vec2(4.0, -3.0)];
            p.add(egui::Shape::line(pts, w));
        }
        StackKind::Manual => {
            for dy in [-3.0, 0.0, 3.0] {
                p.line_segment([c + egui::vec2(-4.0, dy), c + egui::vec2(4.0, dy)], w);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_series_view_has_its_own_open_state() {
        // the view "Serien": one tile per series unless opened there; its stored state does not count there
        let st = Stack { id: 1, kind: StackKind::Series, origin: "auto".into(), cover: None, cover_by_user: false, collapsed: false, reviewed: None, reason: Default::default(), day: None, images: vec![1, 2], ordered: false };
        let mut open = std::collections::HashSet::new();
        assert!(super::collapsed(&st, true, &open), "a tile in the view \"Serien\"");
        assert!(!super::collapsed(&st, false, &open), "elsewhere the stored state");
        open.insert(1);
        assert!(!super::collapsed(&st, true, &open), "opened in the view \"Serien\"");
    }

    use super::*;
    use crate::series_job::{empty_state, Phase, Shown};

    fn texts(output: &egui::FullOutput) -> Vec<String> {
        output.shapes.iter().filter_map(|s| if let egui::epaint::Shape::Text(t) = &s.shape { Some(t.galley.text().to_string()) } else { None }).collect()
    }

    #[test]
    fn series_row_is_there_without_series_and_says_what_happens() {
        // the detection's state is process-wide (other tests run a pass or switch it): fixed for this test
        use crate::series_job::{RowState, Shown};
        crate::series_job::fix_row_state(Some(RowState { enabled: true, shown: Shown::Hidden, passed: false, low_power: false }));
        let ctx = egui::Context::default();
        let mut library = LibraryView::new(&ctx);
        assert!(library.series.stacks.is_empty());
        let out = crate::ui_test::run(&ctx, egui::RawInput::default(), |ui| library.series_row(ui));
        crate::series_job::fix_row_state(None);
        let t = texts(&out);
        assert!(t.iter().any(|s| s == "Serien"), "{t:?}");
        // the state of the detection in the row's number column (not started in this test: about to begin)
        assert!(t.iter().any(|s| s == "sucht …"), "{t:?}");
        // symbol, name and number column – no line of its own below the row
        assert_eq!(t.len(), 3, "{t:?}");
    }

    /// The number column: the detection's state while it searches or nothing is there, else "n offen".
    #[test]
    fn series_row_count_says_state_or_open() {
        assert_eq!(super::series_row_count(true, 0, "keine").as_deref(), Some("keine"));
        // series there: the backlog, also while the search runs (no swap with "sucht …")
        assert_eq!(super::series_row_count(false, 3, "sucht 19/27").as_deref(), Some("3 ungesichtet"));
        assert_eq!(super::series_row_count(false, 0, "x"), None);
    }

    /// The row keeps its height when the first series is found (before: everything below moved up).
    #[test]
    fn series_row_keeps_its_height() {
        let ctx = egui::Context::default();
        let mut library = LibraryView::new(&ctx);
        let height = |library: &mut LibraryView| {
            let mut hgt = 0.0;
            crate::ui_test::run(&ctx, egui::RawInput::default(), |ui| {
                let top = ui.cursor().top();
                library.series_row(ui);
                hgt = ui.cursor().top() - top;
            });
            hgt
        };
        let without = height(&mut library);
        library.series.set(vec![Stack {
            id: 1,
            kind: StackKind::Series,
            origin: "auto".into(),
            cover: None,
            cover_by_user: false,
            collapsed: true,
            reviewed: None,
            reason: Default::default(),
            day: None,
            images: vec![1, 2],
            ordered: false,
        }]);
        let with = height(&mut library);
        assert!(without > 0.0);
        assert_eq!(with, without);
        // as high as one row of the catalog (28 pt since 1.7, plus the spacing), no extra line
        assert!(without <= crate::library_ui::LIST_ROW_H + egui::Style::default().spacing.item_spacing.y + 0.5, "{without}");
    }

    /// Library rows for the stack tests: RAW `image` with an optional camera JPEG `image + 100` (same name).
    fn rows_with_pairs(raws: &[(i64, &str, bool)]) -> Vec<Row> {
        let mut v = Vec::new();
        for &(image, name, jpeg) in raws {
            let mut raw = Row { image, file: image, folder: 1, name: format!("{name}.DNG"), format: "DNG".into(), capture: Some(format!("2026-11-01T10:00:{:02}", image)), ..Row::default() };
            if jpeg {
                raw.sidecar_jpeg = Some(image + 100);
                v.push(Row { image: image + 100, file: image + 100, folder: 1, name: format!("{name}.JPG"), format: "JPG".into(), capture: raw.capture.clone(), jpeg_for: Some(image), ..Row::default() });
            }
            v.push(raw);
        }
        v
    }

    fn stack(id: i64, images: Vec<i64>, collapsed: bool) -> Stack {
        Stack { id, kind: StackKind::Series, origin: "auto".into(), cover: Some(images[0]), cover_by_user: false, collapsed, reviewed: None, reason: Default::default(), day: None, images, ordered: false }
    }

    /// The grid's numbers after filtering: (image, tile text) in grid order.
    fn numbers(library: &mut LibraryView, shown: impl Fn(&Row) -> bool) -> Vec<(i64, String)> {
        let v: Vec<usize> = (0..library.rows.len()).filter(|&i| shown(&library.rows[i]) && !(library.stack && library.rows[i].jpeg_for.is_some())).collect();
        let out = library.series_collapse(v);
        out.iter().map(|&i| library.rows[i].image).filter_map(|b| library.series.marks.get(&b).map(|m| (b, tile_number(m)))).collect()
    }

    fn library_with(rows: Vec<Row>, stacks: Vec<Stack>) -> LibraryView {
        let ctx = egui::Context::default();
        let mut library = LibraryView::new(&ctx);
        // no library behind the rows: the series of the test's shared library (other tests write theirs at the same
        // time) would replace the given stacks at the next poll
        library.db = None;
        library.stack = true;
        library.index = rows.iter().enumerate().map(|(i, z)| (z.image, i)).collect();
        library.rows = Arc::new(rows);
        library.series.set(stacks);
        library
    }

    /// Found in 1.3.2: the grouping puts RAW and camera JPEG of a shot into the series; the JPEG folded into its
    /// RAW took a number of its own, so the grid showed "1/4, 2/4, 4/4" (and "1/3, 3/3"). The numbers now count the
    /// shown pictures and run without gaps.
    #[test]
    fn numbers_skip_no_place_for_a_folded_camera_jpeg() {
        // series A: 1 (+JPEG), 2; series B: 3, 4 (+JPEG), 5 – in capture order, as the grouping writes them
        let rows = rows_with_pairs(&[(1, "S5399", true), (2, "S5400", false), (3, "S5396", false), (4, "S5397", true), (5, "S5398", false)]);
        let mut library = library_with(rows, vec![stack(1, vec![1, 101, 2], false), stack(2, vec![3, 4, 104, 5], false)]);
        // grid newest first (default): the members still stand in file order
        let n = numbers(&mut library, |_| true);
        let text = |b: i64| n.iter().find(|x| x.0 == b).map(|x| x.1.clone()).unwrap();
        assert_eq!((text(1).as_str(), text(2).as_str()), ("1/2", "2/2"), "{n:?}");
        assert_eq!((text(3).as_str(), text(4).as_str(), text(5).as_str()), ("1/3", "2/3", "3/3"), "{n:?}");
        // the members stand together in the order of their numbers
        let b: Vec<&str> = n.iter().filter(|x| [3, 4, 5].contains(&x.0)).map(|x| x.1.as_str()).collect();
        assert_eq!(b, ["1/3", "2/3", "3/3"]);
        // sorted by name: the same order
        library.sort_order = SortOrder::Name;
        let n = numbers(&mut library, |_| true);
        let b: Vec<(i64, &str)> = n.iter().filter(|x| [3, 4, 5].contains(&x.0)).map(|x| (x.0, x.1.as_str())).collect();
        assert_eq!(b, [(3, "1/3"), (4, "2/3"), (5, "3/3")]);
        // the explanation counts pictures, not files
        assert_eq!(library.stack_pictures(&library.series.stacks[1]), 3);
        // without RAW+JPEG stacks the camera JPEG is a tile of its own and gets its own number
        library.stack = false;
        let n = numbers(&mut library, |_| true);
        let b: Vec<&str> = n.iter().filter(|x| [3, 4, 104, 5].contains(&x.0)).map(|x| x.1.as_str()).collect();
        assert_eq!(b, ["1/4", "2/4", "3/4", "4/4"]);
    }

    /// Filmstrip: a double click on a collapsed series opens it; a double click on the
    /// photo that was already active closes its open series (only this one); on a photo not active before nothing.
    /// The number button acts like the grid's (open / close), and the comparison holding a series greys it.
    #[test]
    fn filmstrip_double_click_opens_and_closes_one_series() {
        let rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false), (4, "D", false), (5, "E", false)]);
        let mut library = library_with(rows, vec![stack(1, vec![1, 2], true), stack(2, vec![3, 4], false)]);
        library.sort_order = SortOrder::Name;
        let all: Vec<usize> = (0..library.rows.len()).collect();
        let marks = |l: &mut LibraryView| {
            l.series_collapse(all.clone());
        };
        marks(&mut library);
        // collapsed series 1: a double click opens it, the photo stays active
        assert!(library.series.marks[&1].collapsed);
        assert_eq!(library.strip_double_click(1, false), Some(1));
        assert!(!library.series.stacks[0].collapsed);
        assert!(library.series.stacks[1].collapsed == false, "the other series stays as it was");
        marks(&mut library);
        // open series 2, photo 4 not active before the double click: nothing
        assert_eq!(library.strip_double_click(4, false), None);
        assert!(!library.series.stacks[1].collapsed);
        // photo 4 active before: its series closes, its cover becomes active; series 1 stays open
        library.active = Some(4);
        assert_eq!(library.strip_double_click(4, true), Some(3));
        assert!(library.series.stacks[1].collapsed);
        assert!(!library.series.stacks[0].collapsed);
        marks(&mut library);
        // the number button: open / close as on the grid tile, its tooltip names the double click
        let m = library.strip_mark(3).expect("number on the cover");
        assert!(m.usable && m.text == "2", "{}", m.text);
        // at most two lines: the reason of the series, then the action
        assert!(m.tip.lines().count() <= 2 && m.tip.contains("Serie aufklappen"), "{}", m.tip);
        assert!(!m.tip.contains(" Fotos"), "the number is on the button already: {}", m.tip);
        library.strip_mark_click(3);
        assert!(!library.series.stacks[1].collapsed);
        // held open by the comparison: greyed, nothing happens
        marks(&mut library);
        library.series.marks.get_mut(&3).unwrap().held = true;
        let m = library.strip_mark(3).unwrap();
        assert!(!m.usable && m.tip.contains("bleiben aufgeklappt"), "{}", m.tip);
        assert_eq!(library.strip_double_click(3, true), None);
        assert!(!library.series.stacks[1].collapsed);
    }

    /// The cover of an expanded stack carries the cover symbol and says so in its tooltip (still two lines at most);
    /// it follows a new cover at once, and a collapsed stack shows none (its tile stands for the cover).
    #[test]
    fn the_cover_of_an_open_stack_is_marked() {
        let rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false)]);
        let mut library = library_with(rows, vec![stack(1, vec![1, 2, 3], false)]);
        library.sort_order = SortOrder::Name;
        let all: Vec<usize> = (0..library.rows.len()).collect();
        library.series_collapse(all.clone());
        let covers = |l: &LibraryView| [1, 2, 3].map(|i| l.strip_mark(i).is_some_and(|m| m.cover));
        assert_eq!(covers(&library), [true, false, false]);
        let m = library.strip_mark(1).unwrap();
        assert!(m.tip.starts_with("Titelfoto") && m.tip.lines().count() <= 2, "{}", m.tip);
        assert!(!library.strip_mark(2).unwrap().tip.contains("Titelfoto"));
        library.series.stacks[0].cover = Some(3);
        assert_eq!(covers(&library), [false, false, true]);
        library.series.stacks[0].collapsed = true;
        library.series_collapse(all);
        assert_eq!(covers(&library), [false, false, false]);
    }

    /// A member hidden by a filter: the shown ones are numbered 1…n of the shown; collapsed: "shown/all".
    /// Wish of a tester: in the view "Serien" a series opens like everywhere (number button, S, double click in the
    /// filmstrip, ↩), its photos stand together in the grid and the filmstrip (the same list), the others stay tiles;
    /// closing brings the tile back. Comparing stays reachable (N, context menu).
    #[test]
    fn a_series_opens_in_the_series_view() {
        let rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false), (4, "D", false), (5, "E", false)]);
        let mut library = library_with(rows, vec![stack(1, vec![1, 2, 3], true), stack(2, vec![4, 5], false)]);
        library.source = Source::Series;
        let tiles = |library: &mut LibraryView| numbers(library, |_| true);
        let n = tiles(&mut library);
        assert_eq!(n.len(), 2, "one tile per series: {n:?}");
        // the number button of the first series: open (no comparison)
        library.series_command(StackCmd::Toggle, 1, &mut Vec::new());
        assert!(library.compare_request.is_none());
        let n = tiles(&mut library);
        let images: Vec<i64> = n.iter().map(|x| x.0).collect();
        assert_eq!(images.len(), 4, "three photos and the other tile: {n:?}");
        assert!([1, 2, 3].iter().all(|b| images.contains(b)));
        let place: Vec<usize> = [1, 2, 3].iter().map(|b| images.iter().position(|x| x == b).unwrap()).collect();
        assert!(place.windows(2).all(|w| w[1] == w[0] + 1), "the members stand together: {images:?}");
        assert_eq!(n.iter().filter(|x| [1, 2, 3].contains(&x.0)).map(|x| x.1.as_str()).collect::<Vec<_>>(), ["1/3", "2/3", "3/3"]);
        // the stored state is not touched (the other views keep theirs)
        assert!(library.series.stacks[0].collapsed);
        // the filmstrip's number button is usable there, its double click and ↩ open too
        assert!(library.strip_mark(4).is_some_and(|m| m.usable));
        library.active = Some(4);
        assert!(library.enter_expand());
        assert_eq!(tiles(&mut library).len(), 5);
        // close again: the tile comes back, the cover is the active photo
        library.active = Some(2);
        library.series_command(StackCmd::Toggle, 2, &mut Vec::new());
        assert_eq!(library.active, Some(1));
        assert_eq!(tiles(&mut library).len(), 3);
        // comparing is still there: the menu's command on the tile
        library.series_command(StackCmd::Review, 1, &mut Vec::new());
        assert!(library.compare_request.is_some());
        // the real way through the filtering of the grid (as the app draws it)
        library.compare_request = None;
        library.series.view_open.clear();
        library.refilter = true;
        library.apply_filter();
        assert_eq!(library.visible.len(), 2, "tiles");
        let first = library.rows[library.visible[0]].image;
        library.series_command(StackCmd::Toggle, first, &mut Vec::new());
        library.apply_filter();
        assert!(library.visible.len() > 2, "opened in the grid: {:?}", library.visible);
    }

    /// "Alle ungesichteten übernehmen …": the scope is the open series with a tile in the view (filters count),
    /// not reviewed ones, not own stacks; with none it says so instead of asking.
    #[test]
    fn accepting_all_takes_the_open_series_shown() {
        let rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false), (4, "D", false), (5, "E", false), (6, "F", false), (7, "G", false), (8, "H", false)]);
        let mut reviewed = stack(3, vec![5, 6], true);
        reviewed.reviewed = Some(1);
        let mut own = stack(4, vec![7, 8], true);
        own.kind = StackKind::Manual;
        let mut library = library_with(rows, vec![stack(1, vec![1, 2], true), stack(2, vec![3, 4], true), reviewed, own]);
        library.source = Source::Series;
        numbers(&mut library, |_| true);
        let ids = |library: &LibraryView| library.open_series_shown().iter().map(|&k| library.series.stacks[k].id).collect::<Vec<_>>();
        assert_eq!(ids(&library), [1, 2]);
        // a filter hides series 2: only series 1 is meant
        numbers(&mut library, |z| z.image != 3 && z.image != 4);
        assert_eq!(ids(&library), [1]);
        let mut actions = Vec::new();
        library.series_accept_request(&mut actions);
        assert_eq!(library.series.accept_ask.as_deref(), Some(&[1][..]), "asks first");
        assert!(actions.is_empty());
        // nothing open shown: no question, the reason in the status line
        library.series.accept_ask = None;
        numbers(&mut library, |z| z.image >= 5);
        library.series_accept_request(&mut actions);
        assert!(library.series.accept_ask.is_none());
        assert_eq!(actions.len(), 1);
        // taking over marks them reviewed at once in the grid (written in the background, one ⌘Z)
        library.series_accept(vec![1, 3]);
        assert!(library.series.stacks[0].reviewed.is_some());
        assert!(library.series.stacks[1].reviewed.is_none(), "not asked about");
    }

    #[test]
    fn numbers_of_a_filtered_stack_have_no_gap() {
        let rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false), (4, "D", false)]);
        let mut library = library_with(rows, vec![stack(1, vec![1, 2, 3, 4], false)]);
        library.sort_order = SortOrder::Name;
        let n = numbers(&mut library, |z| z.image != 2);
        assert_eq!(n, [(1, "1/3".to_string()), (3, "2/3".to_string()), (4, "3/3".to_string())]);
        library.series.stacks[0].collapsed = true;
        assert_eq!(numbers(&mut library, |z| z.image != 2), [(1, "3 von 4".to_string())]);
    }

    /// Found in 1.4.2: tiles said "1/1" and a click "expanded" the series to the same photo. A stack of which only
    /// one picture is shown is no stack in that view: no number, no ground, nothing to expand – expanded or collapsed,
    /// hidden by a filter (e.g. the rest rejected and hidden), by a virtual copy beside its original, or because the
    /// other members are not in the library any more. Two or more shown keep their marks ("2/4").
    #[test]
    fn a_stack_with_one_shown_photo_has_no_marks() {
        let rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false), (4, "D", false), (5, "E", false)]);
        let mut library = library_with(rows, vec![stack(1, vec![1, 2, 3, 4], false)]);
        // expanded, the rest hidden: before "1/1"
        let v: Vec<usize> = (0..library.rows.len()).filter(|&i| [1, 5].contains(&library.rows[i].image)).collect();
        let out = library.series_collapse(v);
        assert_eq!(out.len(), 2, "the photo stays in the grid");
        assert!(library.series.marks.is_empty(), "{:?}", library.series.marks);
        assert_eq!(library.series_all(), SeriesAll::None, "nothing to fold in this view");
        assert!(library.toggle_refused(1).is_some(), "the menu entry is greyed with the reason");
        // S on it does nothing (its state stays, no hidden change)
        library.series_command(StackCmd::Toggle, 1, &mut Vec::new());
        assert!(!library.series.stacks[0].collapsed);
        // collapsed, one shown: no "1/4" either
        library.series.stacks[0].collapsed = true;
        assert!(numbers(&mut library, |z| z.image == 2).is_empty());
        // two shown: the marks stay
        assert_eq!(numbers(&mut library, |z| z.image == 2 || z.image == 3), [(2, "2 von 4".to_string())]);
        library.series.stacks[0].collapsed = false;
        assert_eq!(numbers(&mut library, |z| z.image == 2 || z.image == 3).len(), 2);
        assert!(library.toggle_refused(2).is_none());
    }

    /// An original with its virtual copy is one picture: no stack marks when the rest is hidden.
    #[test]
    fn original_and_virtual_copy_alone_have_no_marks() {
        let mut rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false)]);
        rows.push(Row { image: 50, file: 1, folder: 1, name: "A.DNG".into(), format: "DNG".into(), copy: Some("Kopie 1".into()), capture: rows[0].capture.clone(), ..Row::default() });
        let mut library = library_with(rows, vec![stack(1, vec![1, 2, 3], false)]);
        assert!(numbers(&mut library, |z| z.file == 1).is_empty());
        // with a second picture both tiles of the original are numbered
        assert_eq!(numbers(&mut library, |z| z.file == 1 || z.file == 2).len(), 3);
    }

    /// A stack whose other members are not in the library (hidden for good, not loaded) shows no marks, not even in
    /// the view "Serien", which keeps a stack of two or more pictures even when a filter shows only one ("1/4").
    #[test]
    fn a_stack_of_one_picture_is_none_also_in_the_series_view() {
        let rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false), (4, "D", false), (5, "E", false)]);
        // stack 2: 5 and an image the library does not have
        let mut library = library_with(rows, vec![stack(1, vec![1, 2, 3, 4], false), stack(2, vec![5, 99], false)]);
        assert_eq!(library.stack_pictures(&library.series.stacks[1]), 1);
        assert_eq!(numbers(&mut library, |_| true).iter().filter(|x| x.0 == 5).count(), 0);
        library.source = Source::Series;
        let n = numbers(&mut library, |z| z.image == 3 || z.image == 5);
        assert_eq!(n, [(3, "1 von 4".to_string())], "the series view: one tile per series, its click compares all four");
    }

    /// Found in 1.5.0-test.5: comparing a collapsed bracket of 5 showed one photo in the filmstrip, the others
    /// could not be reached. While comparing, every stack of a compared photo stands open with all its members (also
    /// in the view "Serien" and with a filter that hides members); closing brings back its own state. The button
    /// "all series" is never silent: with only held stacks shown it is greyed with the reason.
    #[test]
    fn compared_series_stand_open_in_the_filmstrip() {
        let mut rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false), (4, "D", false), (5, "E", false), (6, "F", false), (7, "G", false)]);
        for z in rows.iter_mut() {
            z.flag = if z.image <= 2 { 1 } else { -1 };
        }
        let mut library = library_with(rows, vec![stack(1, vec![1, 2, 3, 4, 5], true), stack(2, vec![6, 7], true)]);
        library.filter.flags = FLAG_PICKED;
        library.source = Source::All;
        let visible = |library: &mut LibraryView| {
            library.refilter = true;
            library.apply_filter();
            library.visible.iter().map(|&i| library.rows[i].image).collect::<Vec<_>>()
        };
        // before: the collapsed series is one tile (the rest is rejected and hidden as well)
        assert_eq!(visible(&mut library), [1]);
        // compare 1 and 3 of it: all five stand open, numbered 1/5 … 5/5
        library.selection = [1, 3].into_iter().collect();
        library.active = Some(1);
        library.nothing_selected = false;
        library.compare_start(None, None);
        let mut v = visible(&mut library);
        v.sort();
        assert_eq!(v, [1, 2, 3, 4, 5]);
        assert!(library.series.marks.values().all(|m| !m.collapsed && m.held && m.shown == 5));
        assert!(library.series.stacks[0].collapsed, "held open in memory only: the stack's own state stays");
        assert_eq!(library.series_all(), SeriesAll::Held);
        let (_, tip, usable) = SeriesAll::Held.look();
        assert!(!usable && !tip.is_empty());
        // a photo of the other series taken in: that one opens too (its members are rejected, still shown)
        library.compare_hold(&[6]);
        assert_eq!(visible(&mut library).len(), 7);
        // the view "Serien" keeps the compared series open as well
        library.source = Source::Series;
        assert_eq!(visible(&mut library).len(), 7);
        // a source holding only part of the series (a series across two folders, the filmstrip showed
        // one of eight compared photos): the members from outside stand beside it, not counted as photos of the source
        library.source = Source::Recent;
        library.last_run = Some(1);
        let mut rows = (*library.rows).clone();
        for z in rows.iter_mut() {
            z.run = (z.image == 1).then_some(1);
        }
        library.rows = Arc::new(rows);
        assert_eq!(visible(&mut library).len(), 7);
        assert_eq!(library.source_total, 1);
        library.source = Source::All;
        // closed: back to one tile
        library.compare_close();
        assert_eq!(visible(&mut library), [1]);
        assert!(library.series.held.is_empty());
    }

    /// The button "all series": its state follows the shown stacks (mixed: expand), a click toggles all, the view
    /// "Serien" and a view without stacks grey it out.
    #[test]
    fn all_series_button_state_and_toggle() {
        let rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false), (4, "D", false), (5, "E", false)]);
        let mut library = library_with(rows, vec![stack(1, vec![1, 2], false), stack(2, vec![3, 4], true)]);
        let shown = |library: &mut LibraryView| {
            numbers(library, |_| true);
            library.series_all()
        };
        // mixed: one open, one collapsed → a click expands all
        assert_eq!(shown(&mut library), SeriesAll::Expand);
        library.series_all_click();
        assert!(library.series.stacks.iter().all(|s| !s.collapsed));
        assert_eq!(shown(&mut library), SeriesAll::Collapse);
        // all open → a click collapses all; ⇧S does the same
        library.series_all_click();
        assert!(library.series.stacks.iter().all(|s| s.collapsed));
        assert_eq!(shown(&mut library), SeriesAll::Expand);
        library.series_toggle_all();
        assert!(library.series.stacks.iter().all(|s| !s.collapsed));
        // only photos outside any stack shown: greyed, a click changes nothing
        numbers(&mut library, |z| z.image == 5);
        assert_eq!(library.series_all(), SeriesAll::None);
        library.series_all_click();
        assert!(library.series.stacks.iter().all(|s| !s.collapsed));
        // the view "Serien": its tiles start closed whatever the stored state; ⇧S opens them there only
        library.source = Source::Series;
        assert_eq!(shown(&mut library), SeriesAll::Expand);
        library.series_all_click();
        assert_eq!(shown(&mut library), SeriesAll::Collapse);
        assert_eq!(library.series.view_open.len(), 2);
        library.series_all_click();
        assert!(library.series.view_open.is_empty());
        assert!(library.series.stacks.iter().all(|s| !s.collapsed), "the stored state of the other views stays");
        // greyed states say why, usable ones carry the shortcut
        for (st, usable) in [(SeriesAll::None, false), (SeriesAll::Expand, true), (SeriesAll::Collapse, true)] {
            let (_, tip, u) = st.look();
            assert_eq!(u, usable);
            assert!(!tip.is_empty());
            assert_eq!(tip.contains(&crate::shortcuts::display("stack_toggle_all")), usable, "{tip}");
        }
        assert_ne!(SeriesAll::Expand.look().0, SeriesAll::Collapse.look().0);
    }

    /// ⇧S works wherever the list is shown (it comes from main.rs, not from drawing the grid) and
    /// never silently: where it does nothing the status line says why; "Vergleichen" with one photo of a series
    /// active compares the series (as N).
    #[test]
    fn shift_s_says_why_and_the_compare_button_takes_the_series() {
        let rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false)]);
        let mut library = library_with(rows, vec![stack(7, vec![1, 2], true)]);
        numbers(&mut library, |_| true);
        assert!(library.stack_menu_command(StackMenu::ToggleAll).is_empty());
        assert!(!library.series.stacks[0].collapsed, "opened");
        // the view "Serien": ⇧S opens its tiles there (only in that view)
        library.source = Source::Series;
        numbers(&mut library, |_| true);
        assert!(library.stack_menu_command(StackMenu::ToggleAll).is_empty());
        assert_eq!(library.series.view_open.len(), 1);
        library.source = Source::All;
        library.active = Some(1);
        library.nothing_selected = false;
        assert_eq!(library.button_series(), Some(7));
        library.active = Some(3);
        assert_eq!(library.button_series(), None, "a photo outside any series");
    }

    /// When a collapsed series comes to cover the active photo (regrouping, the view "Serien") or the active
    /// photo leaves the library (⌘Z of an HDR), the active one becomes the tile of its own series or one of the photos
    /// it was stacked with – never the photo at its old place, which may belong to another series.
    #[test]
    fn the_active_photo_stays_in_its_own_series() {
        let rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false), (4, "D", false), (5, "E", false), (6, "F", false)]);
        let mut library = library_with(rows, vec![stack(1, vec![1, 2, 3], false), stack(2, vec![4, 5, 6], false)]);
        library.source = Source::All;
        library.sort_order = SortOrder::Name;
        let filter = |library: &mut LibraryView| {
            library.refilter = true;
            library.apply_filter();
        };
        library.active = Some(6);
        library.nothing_selected = false;
        filter(&mut library);
        // the series of 6 collapses (a regrouping, or another session): its tile, not the photo now at its place
        library.series.stacks[1].collapsed = true;
        filter(&mut library);
        assert_eq!(library.active, Some(4), "the cover of its own series");
        // the active photo leaves the library (⌘Z of a merged photo): one of the photos it was stacked with
        library.series.stacks[1].collapsed = false;
        library.active = Some(5);
        filter(&mut library);
        let rows: Vec<Row> = library.rows.iter().filter(|z| z.image != 5).cloned().collect();
        library.index = rows.iter().enumerate().map(|(i, z)| (z.image, i)).collect();
        library.rows = Arc::new(rows);
        library.series.set(vec![stack(1, vec![1, 2, 3], false), stack(2, vec![4, 6], false)]);
        filter(&mut library);
        assert!(matches!(library.active, Some(4 | 6)), "{:?}", library.active);
    }

    /// ←/→ pass a collapsed series as one tile; ⌥→ goes into it (first member, then through the members), ⌥ out of it
    /// closes it again (in memory only); ⌥← enters at the last member.
    #[test]
    fn alt_arrows_go_into_a_collapsed_series_and_close_it_behind() {
        let rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false), (4, "D", false), (5, "E", false)]);
        let mut library = library_with(rows, vec![stack(1, vec![2, 3, 4], true)]);
        library.source = Source::All;
        library.sort_order = SortOrder::Name;
        let filter = |l: &mut LibraryView| {
            l.refilter = true;
            l.apply_filter();
        };
        let shown = |l: &LibraryView| l.visible.iter().map(|&i| l.rows[i].image).collect::<Vec<_>>();
        library.active = Some(1);
        library.nothing_selected = false;
        filter(&mut library);
        assert_eq!(shown(&library), [1, 2, 5], "collapsed: one tile");
        // plain →: over the series as one tile
        library.step_external(1);
        assert_eq!(library.active, Some(2));
        library.step_external(1);
        assert_eq!(library.active, Some(5));
        // ⌥← from 5: into the series at its last member
        assert!(library.series_step(false));
        assert!(library.list_pending());
        filter(&mut library);
        assert_eq!(shown(&library), [1, 2, 3, 4, 5]);
        assert_eq!(library.active, Some(4));
        assert!(!library.series.stacks[0].collapsed);
        assert!(library.take_strip_keep(), "the strip keeps the series in place");
        // ⌥← through the members, then out: the series closes again
        assert!(library.series_step(false));
        assert_eq!(library.active, Some(3));
        library.series_step(false);
        library.series_step(false);
        assert_eq!(library.active, Some(1));
        assert!(library.series.stacks[0].collapsed, "left: closed again");
        filter(&mut library);
        assert_eq!(shown(&library), [1, 2, 5]);
        // ⌥→ on the collapsed tile itself: the cover (first member) is skipped, the second one becomes active
        library.step_external(1);
        assert_eq!(library.active, Some(2));
        library.series_step(true);
        filter(&mut library);
        assert_eq!(library.active, Some(3));
        // a plain arrow out of it closes it as well
        library.step_external(1);
        library.step_external(1);
        assert_eq!(library.active, Some(5));
        library.series_poll();
        assert!(library.series.stacks[0].collapsed);
        // an ordinary S on a series opened by ⌥ makes it an ordinary stack (no closing behind)
        filter(&mut library);
        library.active = Some(1);
        library.series_step(true);
        filter(&mut library);
        assert_eq!(library.active, Some(2));
        library.series_command(StackCmd::Toggle, 2, &mut Vec::new());
        assert!(library.series.peek.is_none());
    }

    /// ↩ on a collapsed series opens it (the cover stays active); elsewhere ↩ keeps its meaning (`false`).
    #[test]
    fn return_opens_a_collapsed_series_only() {
        let rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false)]);
        let mut library = library_with(rows, vec![stack(1, vec![2, 3], true)]);
        library.source = Source::All;
        library.sort_order = SortOrder::Name;
        library.active = Some(1);
        library.nothing_selected = false;
        library.refilter = true;
        library.apply_filter();
        assert!(!library.enter_expand(), "no series: ↩ opens the photo");
        library.active = Some(2);
        assert!(library.enter_expand());
        assert!(!library.series.stacks[0].collapsed);
        assert_eq!(library.active, Some(2));
        library.refilter = true;
        library.apply_filter();
        assert!(!library.enter_expand(), "open series: ↩ opens the photo");
    }

    /// ⌥→/← on the collapsed tile whose cover stands in the middle of the series (cover _02) go on from the
    /// cover's own place in file order: → to _03, ← to _01.
    #[test]
    fn alt_arrows_from_a_cover_in_the_middle_go_from_its_place() {
        let rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false), (4, "D", false), (5, "E", false)]);
        let mut s = stack(1, vec![2, 3, 4], true);
        s.cover = Some(3);
        let mut library = library_with(rows, vec![s]);
        library.source = Source::All;
        library.sort_order = SortOrder::Name;
        let filter = |l: &mut LibraryView| {
            l.refilter = true;
            l.apply_filter();
        };
        library.active = Some(3);
        library.nothing_selected = false;
        filter(&mut library);
        assert!(library.series_step(true));
        filter(&mut library);
        assert_eq!(library.active, Some(4));
        // back to the cover's tile, then ⌥←
        library.active = Some(5);
        library.series_poll();
        filter(&mut library);
        assert!(library.series.stacks[0].collapsed);
        library.active = Some(3);
        assert!(library.series_step(false));
        filter(&mut library);
        assert_eq!(library.active, Some(2));
        // the cover as the last member: ⌥→ leaves the series to the next tile
        library.active = Some(1);
        library.series_poll();
        filter(&mut library);
        library.series.stacks[0].cover = Some(4);
        filter(&mut library);
        library.active = Some(4);
        assert!(library.series_step(true));
        filter(&mut library);
        assert_eq!(library.active, Some(5));
    }

    /// Reading the stacks again keeps what is only in memory – a series opened by ⌥ – and an open / closed state
    /// written in the background that the load may have read before (race with the writer); a load started after the
    /// write finished counts as it is.
    #[test]
    fn a_reload_keeps_states_not_yet_stored() {
        let mut v = SeriesView::default();
        v.set(vec![stack(1, vec![1, 2], true), stack(2, vec![3, 4], true)]);
        // opened by a click: written in the background
        v.stacks[0].collapsed = false;
        let token = v.write_started(&[1], false);
        // a load started before the write finished still says "collapsed"
        v.loads = 1;
        v.adopt(vec![stack(1, vec![1, 2], true), stack(2, vec![3, 4], true)], 1);
        assert!(!v.stacks[0].collapsed, "the click stays");
        v.write_done(token, true);
        // the same old load arriving late: still kept
        v.adopt(vec![stack(1, vec![1, 2], true), stack(2, vec![3, 4], true)], 1);
        assert!(!v.stacks[0].collapsed);
        // a load started after the write: the database counts (here someone closed it again meanwhile)
        v.adopt(vec![stack(1, vec![1, 2], true), stack(2, vec![3, 4], true)], 2);
        assert!(v.stacks[0].collapsed);
        assert!(v.pending.is_empty());
        // a second write replaces the first: the first one finishing does not release it
        let a = v.write_started(&[2], false);
        let b = v.write_started(&[2], true);
        v.write_done(a, true);
        v.adopt(vec![stack(1, vec![1, 2], true), stack(2, vec![3, 4], false)], 5);
        assert!(v.stacks[1].collapsed, "the newer write stays");
        v.write_done(b, true);
        // a series opened by ⌥ only in memory stays open, its stored state is collapsed
        v.peek = Some(2);
        v.adopt(vec![stack(1, vec![1, 2], true), stack(2, vec![3, 4], true)], 9);
        assert!(!v.stacks[1].collapsed);
        assert!(v.stored_collapsed(1), "stored: collapsed (an HDR made from it must not store it open)");
    }

    /// "Vergleichen" in the menu of a collapsed series compares the series (as N), and the keys S / N are named
    /// only on the series of the active photo (they act on that one).
    #[test]
    fn menu_compare_takes_the_series_and_keys_only_on_the_active_one() {
        let rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false), (4, "D", false), (5, "E", false)]);
        let mut library = library_with(rows, vec![stack(1, vec![1, 2], true), stack(2, vec![3, 4], true)]);
        library.source = Source::All;
        library.sort_order = SortOrder::Name;
        library.active = Some(1);
        library.nothing_selected = false;
        library.refilter = true;
        library.apply_filter();
        assert_eq!(library.compare_count(3), 2, "the collapsed series counts as a whole");
        assert_eq!(library.compare_count(5), 1);
        let own = library.strip_mark(1).unwrap();
        let other = library.strip_mark(3).unwrap();
        let s = crate::shortcuts::display("stack_toggle");
        assert!(own.tip.contains(&format!("({s})")), "{}", own.tip);
        assert!(!other.tip.contains(&format!("({s})")), "{}", other.tip);
        // the menu compares the series of the photo it was opened on
        library.active = Some(3);
        assert_eq!(library.button_series(), Some(2));
    }

    /// The number's tooltip says only what the button does not – at most two lines, never
    /// the number again; an own stack has no reason line (the filmstrip names the double click instead).
    #[test]
    fn number_tooltips_are_short() {
        let rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false), (4, "D", false)]);
        let mut bracket = stack(1, vec![1, 2], true);
        bracket.kind = StackKind::Bracket;
        bracket.reason.ev_range = Some(2.0);
        let mut own = stack(2, vec![3, 4], true);
        own.kind = StackKind::Manual;
        own.origin = "user".into();
        let mut library = library_with(rows, vec![bracket, own]);
        library.sort_order = SortOrder::Name;
        library.active = Some(1);
        numbers(&mut library, |_| true);
        let b = library.strip_mark(1).unwrap().tip;
        assert_eq!(b.lines().count(), 2, "{b}");
        assert!(b.starts_with("Belichtungsreihe über 2") && b.contains("Reihe aufklappen"), "{b}");
        let o = library.strip_mark(3).unwrap().tip;
        assert_eq!(o.lines().next(), Some("Stapel aufklappen"), "{o}");
        assert!(o.contains("Doppelklick") && o.lines().count() == 2, "{o}");
        assert!(!b.contains("Fotos") && !o.contains("Fotos"), "{b} / {o}");
    }

    /// The number of another series opens and closes it without touching the active photo; closing makes the
    /// cover active only when the active photo was in that series.
    #[test]
    fn the_number_of_another_series_leaves_the_active_photo() {
        let rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false), (4, "D", false), (5, "E", false)]);
        let mut library = library_with(rows, vec![stack(1, vec![2, 3, 4], true)]);
        library.source = Source::All;
        library.sort_order = SortOrder::Name;
        let filter = |l: &mut LibraryView| {
            l.refilter = true;
            l.apply_filter();
        };
        library.active = Some(5);
        library.nothing_selected = false;
        filter(&mut library);
        library.strip_mark_click(2);
        assert!(!library.series.stacks[0].collapsed, "opened");
        assert_eq!(library.active, Some(5));
        filter(&mut library);
        library.strip_mark_click(3);
        assert!(library.series.stacks[0].collapsed, "closed");
        assert_eq!(library.active, Some(5), "not the cover of the other series");
        // the active photo in the series: closing makes its cover active
        filter(&mut library);
        library.strip_mark_click(2);
        filter(&mut library);
        library.active = Some(4);
        library.strip_mark_click(4);
        assert!(library.series.stacks[0].collapsed);
        assert_eq!(library.active, Some(2));
    }

    /// Texts named after the kind: bracket "Reihe", series "Serie", own stack "Stapel" – tooltip and menu.
    #[test]
    fn texts_name_the_kind() {
        assert_eq!(toggle_text(StackKind::Bracket, true), "Reihe aufklappen");
        assert_eq!(toggle_text(StackKind::Bracket, false), "Reihe zuklappen");
        assert_eq!(toggle_text(StackKind::Series, true), "Serie aufklappen");
        assert_eq!(toggle_text(StackKind::Manual, false), "Stapel zuklappen");
        assert_eq!(kind_texts(StackKind::Bracket).dissolve, "Reihe auflösen");
        let rows = rows_with_pairs(&[(1, "A", false), (2, "B", false), (3, "C", false)]);
        let mut bracket = stack(1, vec![1, 2, 3], true);
        bracket.kind = StackKind::Bracket;
        bracket.reason.ev_range = Some(4.0);
        let mut library = library_with(rows, vec![bracket]);
        library.series_collapse((0..3).collect());
        let m = library.strip_mark(1).unwrap();
        assert!(m.tip.contains("Reihe aufklappen"), "{}", m.tip);
        // the number stands on the button only, the EV with the language's decimal sign
        assert_eq!(m.tip.matches('3').count(), 0, "{}", m.tip);
        assert!(m.tip.contains("4,0 EV") || m.tip.contains("4.0 EV"), "{}", m.tip);
    }

    /// The button keeps its size in every state (no layout jump in the grid row or the filmstrip header).
    #[test]
    fn all_series_button_keeps_its_place() {
        let ctx = egui::Context::default();
        for st in [SeriesAll::None, SeriesAll::Expand, SeriesAll::Collapse, SeriesAll::Held] {
            let mut size = egui::Vec2::ZERO;
            crate::ui_test::run(&ctx, egui::RawInput::default(), |ui| {
                let top = ui.cursor().min;
                series_all_button(ui, st, 26.0, 20.0);
                size = ui.min_rect().max - top;
            });
            assert_eq!(size, egui::vec2(26.0, 20.0), "{st:?}");
        }
    }

    /// Before: N with a selection across series, part of a series or with photos outside any series compared the
    /// whole series of the active photo and dropped the selection, unlike the button "Vergleichen" whose tooltip
    /// names N.
    #[test]
    fn n_compares_a_selection_across_series_as_it_is() {
        let of = |b: i64| match b {
            1..=3 => Some(0),
            4..=6 => Some(1),
            _ => None,
        };
        let len = |_| 3;
        assert_eq!(review_scope(&[2], of, len), ReviewScope::Series);
        assert_eq!(review_scope(&[9], of, len), ReviewScope::Series);
        assert_eq!(review_scope(&[], of, len), ReviewScope::Series);
        // the whole series selected: still the series (with "Weiter")
        assert_eq!(review_scope(&[1, 2, 3], of, len), ReviewScope::Series);
        // two photos of a series of three: just these two
        assert_eq!(review_scope(&[1, 2], of, len), ReviewScope::Selection);
        assert_eq!(review_scope(&[1, 4], of, len), ReviewScope::Selection);
        assert_eq!(review_scope(&[1, 9], of, len), ReviewScope::Selection);
        assert_eq!(review_scope(&[8, 9], of, len), ReviewScope::Selection);
    }

    #[test]
    fn members_stand_in_file_order_merged_first() {
        let m = |file, order| Member { file, stack: 0, order };
        assert_eq!(shown_order(vec![m(30, 2), m(10, 0), m(20, 1), m(30, 2)]), [10, 20, 30]);
        let v = vec![(false, "B_03.CR2".to_string(), 3), (false, "b_01.CR2".to_string(), 1), (true, "B_02-HDR.dng".to_string(), 9), (false, "B_02.CR2".to_string(), 2)];
        assert_eq!(ser::file_order(v), [9, 1, 2, 3]);
    }

    /// Members of the open stack of the active photo are marked (bright bracket, taller end marks, bright number),
    /// the numbers of other stacks are dimmed; without an open stack of the active photo everything stays as before.
    #[test]
    fn open_stack_of_the_active_photo_is_marked() {
        let mark = |stack, collapsed| Mark { stack, pos: 1, total: 3, shown: 3, collapsed, first: true, last: true, alt: false, held: false };
        let marks: HashMap<i64, Mark> = HashMap::from([(1, mark(0, false)), (2, mark(0, false)), (3, mark(1, false)), (4, mark(2, true))]);
        assert_eq!(open_stack(&marks, Some(2)), Some(0));
        assert_eq!(open_stack(&marks, Some(3)), Some(1));
        // a collapsed stack or a photo outside any stack marks nothing
        assert_eq!(open_stack(&marks, Some(4)), None);
        assert_eq!(open_stack(&marks, Some(99)), None);
        assert_eq!(open_stack(&marks, None), None);
        let normal = mark_look(&marks[&1], None);
        let member = mark_look(&marks[&1], Some(0));
        let other = mark_look(&marks[&3], Some(0));
        let other_collapsed = mark_look(&marks[&4], Some(0));
        assert!(member.bracket.r() > normal.bracket.r() && member.width > normal.width && member.tick > normal.tick);
        assert!(member.text.r() >= normal.text.r() && member.ground.a() > normal.ground.a());
        assert!(other.text.r() < normal.text.r() && other_collapsed.text.r() < mark_look(&marks[&4], None).text.r());
        // other stacks keep their bracket; no colour (gold) anywhere
        assert_eq!(other.bracket, normal.bracket);
        for l in [normal, member, other, other_collapsed] {
            assert!(l.bracket.r() == l.bracket.g() && l.bracket.g() == l.bracket.b());
            assert!(l.text.r() == l.text.g() && l.text.g() == l.text.b());
        }
    }

    #[test]
    fn empty_state_lines() {
        // title and at most one short line of state; the explanation is in the card "?"
        let s = empty_state(true, Shown::Searching { phase: Phase::Grouping, done: 3, total: 120 }, false, false);
        assert_eq!((s.short.as_str(), s.title.as_str(), s.line.as_str()), ("Suche …", "Serien werden gesucht", ""), "days looked at are no open work");
        let s = empty_state(true, Shown::Searching { phase: Phase::Signatures, done: 40, total: 2321 }, false, true);
        assert_eq!(s.short, "Suche … 40 von 2\u{202f}321 Fotos · gedrosselt");
        assert_eq!(s.line, "40 von 2\u{202f}321 Fotos · gedrosselt: Stromsparmodus");
        let s = empty_state(true, Shown::WaitIndex, false, false);
        assert_eq!((s.short.as_str(), s.title.as_str(), s.line.as_str()), ("wartet auf den Suchindex", "Serien werden vorbereitet", "Suchindex wird gebaut"));
        assert_eq!(empty_state(true, Shown::WaitPreviews { photos: 37 }, false, false).line, "noch 37 Fotos");
        assert_eq!(empty_state(true, Shown::Hidden, true, false).title, "Noch keine Serien gefunden");
        assert_eq!(empty_state(true, Shown::Hidden, false, false).title, "Serien werden gesucht");
        assert_eq!(empty_state(false, Shown::Hidden, true, false).short, "Erkennung aus");
        let all = [Shown::Hidden, Shown::WaitIndex, Shown::WaitPreviews { photos: 5 }, Shown::Searching { phase: Phase::Quality, done: 1, total: 9 }, Shown::Searching { phase: Phase::Idle, done: 0, total: 0 }];
        for (enabled, shown, passed, slow) in all.iter().flat_map(|&s| [(true, s, false, false), (true, s, true, true), (false, s, true, false)]) {
            let st = empty_state(enabled, shown, passed, slow);
            assert!(!st.line.contains('\n') && st.line.chars().count() <= 48, "one short line: {st:?}");
            assert!(!st.title.contains('\n') && st.title.chars().count() <= 32, "short title: {st:?}");
        }
        // the ways in (keys from shortcuts.rs) are named in the card
        assert!(crate::series_job::help_controls().contains("⌘G"));
    }

    #[test]
    fn menu_commands_without_series() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let dir = sysdirs::temp_dir().join(format!("graineo-series-menu-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        for i in 0..3 {
            image::RgbImage::from_pixel(24, 16, image::Rgb([60, 100, 80])).save(dir.join(format!("image-{i}.png"))).unwrap();
        }
        let ctx = egui::Context::default();
        let mut library = LibraryView::new(&ctx);
        library.browse_folder(&dir, None);
        let ids: Vec<i64> = library.visible.iter().map(|&i| library.rows[i].image).collect();
        assert_eq!(ids.len(), 3);
        let status = |a: &[Action]| a.iter().find_map(|a| if let Action::Status(s) = a { Some(s.clone()) } else { None });
        // nothing to collapse, nothing to dissolve: said in the status bar
        assert_eq!(status(&library.stack_menu_command(StackMenu::ToggleAll)).as_deref(), Some("Noch keine Serien oder Stapel"));
        library.active = Some(ids[0]);
        assert_eq!(status(&library.stack_menu_command(StackMenu::Dissolve)).as_deref(), Some("Das Foto liegt in keiner Serie und keinem Stapel"));
        // photos of a viewed folder are never bundled (stacks live in the library): the reason, nothing else
        library.selection = HashSet::from([ids[0]]);
        library.nothing_selected = false;
        assert_eq!(status(&library.stack_menu_command(StackMenu::Group)).as_deref(), Some(crate::tr(super::view_folder_guard::NEEDS_LIBRARY)));
        // a selection of three photos asks the app for the comparison (photo_compare_ui.rs)
        library.selection = ids.iter().copied().collect();
        let a = library.stack_menu_command(StackMenu::Review);
        assert!(status(&a).is_none(), "{:?}", status(&a));
        assert_eq!(library.take_compare_request(), Some(super::CompareRequest::default()));
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }
}
