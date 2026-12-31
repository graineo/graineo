//! RAW+JPEG pairs in the grid.
//!
//! - With "RAW+JPEG zusammen" a pair is one tile that shows its **shown version** (`library::pair_version`, default
//!   RAW): photo, name and stars of that file. A badge at the bottom left of the photo (where video length and "HDR"
//!   sit; a pair is never either) says it is a pair: "R+J" (RAW shown) or "J+R" in gold (JPEG shown).
//! - A click on the badge **opens** the pair: the other half stands right beside it, at the same place of a series
//!   (both say "2/4"), each half with its letter "R"/"J": gold = the shown version, grey = behind (the tile dimmed).
//!   A click on the grey badge, "Diese Fassung zeigen" in the context menu or ⌥R makes that half the shown one and
//!   closes the pair; a click on the gold one only closes it. While open, the arrow keys walk through both halves and
//!   both can be selected (export, comparison); closed, only the shown version is in the list.
//! - ⌥R on a closed pair (or on every pair of the selection) switches the shown version, as the segment in the Info
//!   panel's section "Paar" does; one ⌘Z takes back the whole step.
//! - A collapsed series shows no pair badge; inside an expanded one every pair has its own.
//! - With "RAW+JPEG einzeln" there are no pairs here: every file is a tile of its own (as before 1.9).
//!
//! The filter judges a pair by its RAW (source, marks, search, columns), which owns the pair's marks; only then the
//! RAW is replaced by the shown version ([`LibraryView::pair_apply`], after the series). Open state only in memory.
//! Submodule of `library_ui` (accesses its fields).

use super::*;
use library::pair_version::Shown;

/// State of the pairs in the grid.
#[derive(Default)]
pub(super) struct PairView {
    /// RAWs (image) of the pairs that show their JPEG (`library::pair_version`, read with the rows)
    pub jpeg: HashSet<i64>,
    /// pairs opened in the grid (RAW image): both halves stand side by side until closed (not stored)
    pub open: HashSet<i64>,
    /// badge of each pair tile drawn (image → mark), filled by [`LibraryView::pair_apply`]
    pub marks: HashMap<i64, PairMark>,
    /// writes of shown versions sent and not back yet: a load in between keeps the versions in memory
    pub writing: usize,
    /// the one-time takeover of camera JPEG marks was started ([`LibraryView::pair_adopt_marks`])
    pub adopt_started: bool,
}

/// The badge of a tile that belongs to a pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairMark {
    /// closed pair: "R+J" (RAW shown) / "J+R" in gold (JPEG shown)
    Closed { jpeg: bool },
    /// one half of an opened pair: its letter; `shown`: it is the shown version (gold), else it stands behind (grey)
    Half { jpeg: bool, shown: bool },
}

impl PairMark {
    /// Text and gold of the badge.
    pub fn look(self) -> (&'static str, bool) {
        match self {
            PairMark::Closed { jpeg: false } => ("R+J", false),
            PairMark::Closed { jpeg: true } => ("J+R", true),
            PairMark::Half { jpeg, shown } => (if jpeg { "J" } else { "R" }, shown),
        }
    }

    /// Tooltip of the badge (what a click does).
    fn tip(self) -> String {
        match self {
            PairMark::Closed { jpeg: false } => crate::tr("RAW+JPEG, das RAW gilt – Klick zeigt beide").to_string(),
            PairMark::Closed { jpeg: true } => crate::tr("RAW+JPEG, das JPEG gilt – Klick zeigt beide").to_string(),
            PairMark::Half { shown: true, .. } => crate::tr("Diese Fassung gilt – Klick klappt das Paar zu").to_string(),
            PairMark::Half { jpeg, shown: false } => lr::with_shortcut(if jpeg { "Das JPEG zeigen" } else { "Das RAW zeigen" }, "pair_switch"),
        }
    }
}

/// An action on files that a pair takes part in ([`LibraryView::pair_scope`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairAction {
    /// delete / Move to Trash
    Delete,
    /// remove from the library (files stay)
    Remove,
    /// "Verschieben nach …"
    Move,
}

/// The photos an action concerns, and what that means for the pairs among them (for the confirmation).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PairScope {
    /// the photos the action works on: the targets and the hidden halves of the closed pairs among them
    pub images: Vec<i64>,
    /// pairs that go as a whole (RAW and camera JPEG)
    pub whole: usize,
    /// halves of opened pairs acted on without their partner
    pub raw_alone: usize,
    pub jpeg_alone: usize,
    /// the partners of those halves: they stay (e.g. not taken along as "camera JPEG" when deleting the RAW)
    pub keep: Vec<i64>,
}

impl PairScope {
    /// Photos as the user counts them: a whole pair is one.
    pub fn pictures(&self) -> usize {
        self.images.len().saturating_sub(self.whole)
    }

    /// The short note for the file count of the delete question, e.g. "RAW und Kamera-JPEG" in
    /// "2 Dateien (RAW und Kamera-JPEG) · 51 MB → Papierkorb" (`None` without pairs).
    pub fn note(&self) -> Option<String> {
        let mut v: Vec<String> = Vec::new();
        match self.whole {
            0 => {}
            1 => v.push(crate::tr("RAW und Kamera-JPEG").to_string()),
            n => v.push(crate::trf!("{n} RAW+JPEG-Paare", n = n)),
        }
        match self.jpeg_alone {
            0 => {}
            1 => v.push(crate::tr("nur das Kamera-JPEG, das RAW bleibt").to_string()),
            n => v.push(crate::trf!("{n} Kamera-JPEGs ohne ihre RAWs", n = n)),
        }
        match self.raw_alone {
            0 => {}
            1 => v.push(crate::tr("nur das RAW, das Kamera-JPEG bleibt").to_string()),
            n => v.push(crate::trf!("{n} RAWs ohne ihre Kamera-JPEGs", n = n)),
        }
        (!v.is_empty()).then(|| v.join("; "))
    }

    /// The lines of a confirmation that say what happens to the pairs (empty without pairs).
    pub fn lines(&self) -> Vec<String> {
        let mut v = Vec::new();
        match self.whole {
            0 => {}
            1 => v.push(crate::tr("2 Dateien: RAW und Kamera-JPEG").to_string()),
            n => v.push(crate::trf!("{n} RAW+JPEG-Paare: je RAW und Kamera-JPEG ({m} Dateien)", n = n, m = 2 * n)),
        }
        match self.jpeg_alone {
            0 => {}
            1 => v.push(crate::tr("Nur das Kamera-JPEG – das RAW bleibt").to_string()),
            n => v.push(crate::trf!("{n} Kamera-JPEGs allein – ihre RAWs bleiben", n = n)),
        }
        match self.raw_alone {
            0 => {}
            1 => v.push(crate::tr("Nur das RAW – das Kamera-JPEG bleibt").to_string()),
            n => v.push(crate::trf!("{n} RAWs allein – ihre Kamera-JPEGs bleiben", n = n)),
        }
        v
    }
}

/// What a click on a pair asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PairCmd {
    /// the badge: open or close the pair, or make the half behind the shown one
    Badge,
    /// context menu "Diese Fassung zeigen"
    ShowThis,
}

/// Draw a pair badge at the bottom left of `photo` (the place and size of [`paint_badge`]).
pub fn paint_pair_badge(p: &egui::Painter, photo: egui::Rect, mark: PairMark, hovered: bool) -> egui::Rect {
    let (text, gold) = mark.look();
    let behind = matches!(mark, PairMark::Half { shown: false, .. });
    let (fill, color) = lr::pair_badge_colors(gold, behind);
    let g = p.layout_no_wrap(text.to_string(), egui::FontId::proportional(10.0), color);
    let size = egui::vec2((g.size().x + 10.0).round().max(16.0), 16.0);
    let r = egui::Rect::from_min_size(photo.left_bottom() + egui::vec2(4.0, -4.0 - size.y), size);
    let fill = if hovered && !gold { lr::HOVER_FILL() } else if hovered { lr::GOLD_HOVER() } else { fill };
    p.rect_filled(r, 2.0, fill);
    if hovered {
        p.rect_stroke(r, 2.0, egui::Stroke::new(1.0, lr::FIELD_STROKE()), egui::StrokeKind::Inside);
    }
    let color = if hovered && !gold { lr::TEXT_STRONG() } else { color };
    p.galley(r.center() - g.size() / 2.0, g, color);
    r
}

impl LibraryView {
    /// The RAW (image) of the pair `image` belongs to; `None`: no pair, a virtual copy, or "RAW+JPEG einzeln".
    pub(crate) fn pair_raw(&self, image: i64) -> Option<i64> {
        if !self.stack {
            return None;
        }
        let z = &self.rows[*self.index.get(&image)?];
        if z.copy.is_some() {
            return None;
        }
        if let Some(j) = z.sidecar_jpeg {
            return self.index.contains_key(&j).then_some(z.image);
        }
        z.jpeg_for.filter(|r| self.index.contains_key(r))
    }

    /// RAW and JPEG (images) of the pair of `raw`.
    fn pair_halves(&self, raw: i64) -> Option<(i64, i64)> {
        let z = &self.rows[*self.index.get(&raw)?];
        Some((raw, z.sidecar_jpeg?))
    }

    /// The shown version of the pair of `raw`.
    pub(super) fn pair_shown_version(&self, raw: i64) -> Shown {
        if self.pair.jpeg.contains(&raw) { Shown::Jpeg } else { Shown::Raw }
    }

    /// Is `image` the JPEG of its pair?
    fn pair_is_jpeg(&self, image: i64) -> bool {
        self.index.get(&image).is_some_and(|&i| self.rows[i].jpeg_for.is_some())
    }

    /// The image of the shown version of `image`'s pair (`image` itself without a pair).
    pub(super) fn pair_tile(&self, image: i64) -> i64 {
        let Some(raw) = self.pair_raw(image) else { return image };
        let Some((r, j)) = self.pair_halves(raw) else { return image };
        if self.pair.open.contains(&raw) {
            return image;
        }
        if self.pair.jpeg.contains(&raw) { j } else { r }
    }

    /// The other half of the closed pair whose tile `image` is: (its image, is it the JPEG). `None`: no pair, or the
    /// pair stands open (each half is a photo of the list then).
    pub fn pair_hidden_half(&self, image: i64) -> Option<(i64, bool)> {
        let raw = self.pair_raw(image)?;
        if self.pair.open.contains(&raw) {
            return None;
        }
        let (r, j) = self.pair_halves(raw)?;
        if image == r { Some((j, true)) } else { Some((r, false)) }
    }

    /// Is `image` the camera JPEG of a RAW+JPEG pair (whatever the switch "zusammen | einzeln")? Develop says so.
    pub fn is_pair_jpeg(&self, image: i64) -> bool {
        self.pair_partner(image).is_some() && self.pair_is_jpeg(image)
    }

    /// ⇧R on the camera JPEG of a pair: its RAW (path and preview key) as the reference.
    pub fn pair_reference(&self, image: i64) -> Option<(PathBuf, u64)> {
        if !self.is_pair_jpeg(image) {
            return None;
        }
        let raw = self.pair_partner(image)?;
        let i = *self.index.get(&raw)?;
        Some((self.path_of(&self.rows[i]), self.key_at(i)))
    }

    /// The badge of `image` in the list shown (grid and filmstrip).
    pub fn pair_mark(&self, image: i64) -> Option<PairMark> {
        self.pair.marks.get(&image).copied()
    }

    /// Does `image` stand behind in an opened pair (its tile dimmed)?
    pub(super) fn pair_behind(&self, image: i64) -> bool {
        matches!(self.pair.marks.get(&image), Some(PairMark::Half { shown: false, .. }))
    }

    /// Is `image` one half of an opened pair (its tile on the pair's card surface)?
    pub(super) fn pair_open_half(&self, image: i64) -> bool {
        matches!(self.pair.marks.get(&image), Some(PairMark::Half { .. }))
    }

    /// The filtered list (RAWs stand for their pairs) with each pair's shown version, an opened pair with both halves
    /// (shown one first); fills the badges. Runs after the series ([`Self::series_collapse`]): their marks move from
    /// the RAW to the shown version; a collapsed series tile gets no badge, the half beside an opened pair the place of
    /// its partner (same number "2/4").
    pub(super) fn pair_apply(&mut self, v: Vec<usize>) -> Vec<usize> {
        if !self.stack {
            return v;
        }
        let mut out = Vec::with_capacity(v.len());
        for i in v {
            let z = &self.rows[i];
            let jpeg = z.sidecar_jpeg.filter(|_| z.copy.is_none()).and_then(|j| self.index.get(&j).copied());
            let Some(ji) = jpeg else {
                out.push(i);
                continue;
            };
            let raw = z.image;
            let jpeg_shown = self.pair.jpeg.contains(&raw);
            let (shown_i, other_i) = if jpeg_shown { (ji, i) } else { (i, ji) };
            let (shown, other) = (self.rows[shown_i].image, self.rows[other_i].image);
            let mark = self.series.marks.remove(&raw);
            if let Some(m) = mark {
                self.series.marks.insert(shown, m);
            }
            if mark.is_some_and(|m| m.collapsed) {
                out.push(shown_i);
                continue;
            }
            if self.pair.open.contains(&raw) {
                out.push(shown_i);
                out.push(other_i);
                if let Some(m) = mark {
                    self.series.marks.insert(shown, super::library_series::Mark { last: false, ..m });
                    self.series.marks.insert(other, super::library_series::Mark { first: false, ..m });
                }
                self.pair.marks.insert(shown, PairMark::Half { jpeg: jpeg_shown, shown: true });
                self.pair.marks.insert(other, PairMark::Half { jpeg: !jpeg_shown, shown: false });
            } else {
                out.push(shown_i);
                self.pair.marks.insert(shown, PairMark::Closed { jpeg: jpeg_shown });
            }
        }
        out
    }

    /// Series membership of camera JPEGs follows their RAW (a stack bundled from a selection holds only the RAW the grid
    /// showed): the series commands and marks then find the shown JPEG too.
    pub(super) fn pair_series_partners(&mut self) {
        if !self.stack {
            return;
        }
        let add: Vec<(i64, usize)> = self
            .series
            .by_image
            .iter()
            .filter_map(|(b, &k)| self.index.get(b).and_then(|&i| self.rows[i].sidecar_jpeg).map(|j| (j, k)))
            .filter(|(j, _)| !self.series.by_image.contains_key(j))
            .collect();
        self.series.by_image.extend(add);
    }

    /// Room the badge takes at the bottom left of its tile, with the gap behind it.
    pub(super) fn pair_badge_width(&self, ui: &egui::Ui, z: &Row) -> f32 {
        self.pair.marks.get(&z.image).map_or(0.0, |m| (ui.painter().layout_no_wrap(m.look().0.to_string(), egui::FontId::proportional(10.0), lr::TEXT()).size().x + 10.0).round().max(16.0) + 3.0)
    }

    /// The badge on a drawn tile (`photo`: the photo's rect); `true` when it was clicked.
    pub(super) fn pair_badge(&self, ui: &egui::Ui, photo: egui::Rect, z: &Row) -> bool {
        let Some(&mark) = self.pair.marks.get(&z.image) else { return false };
        let (text, _) = mark.look();
        let w = (ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(10.0), lr::TEXT()).size().x + 10.0).round().max(16.0);
        let area = egui::Rect::from_min_size(photo.left_bottom() + egui::vec2(4.0, -20.0), egui::vec2(w, 16.0));
        let resp = ui.interact(area, egui::Id::unique(("paar-marke", z.image)), egui::Sense::click());
        let r = paint_pair_badge(ui.painter(), photo, mark, resp.hovered());
        if pair_trace() {
            trace_badge(z, mark, r);
        }
        lr::hover_tip(ui, &resp, &mark.tip());
        resp.clicked()
    }

    /// A click on the badge of `image` or "Diese Fassung zeigen".
    pub(super) fn pair_command(&mut self, cmd: PairCmd, image: i64, actions: &mut Vec<Action>) {
        let Some(raw) = self.pair_raw(image) else { return };
        match (cmd, self.pair.marks.get(&image).copied()) {
            (PairCmd::Badge, Some(PairMark::Closed { .. })) => {
                self.pair.open.insert(raw);
                self.refilter = true;
                pair_log(&format!("pair-open {}", self.pair_name(image)));
            }
            (PairCmd::Badge, Some(PairMark::Half { shown: true, .. })) => self.pair_close(raw, image),
            (_, Some(PairMark::Half { shown: false, .. })) | (PairCmd::ShowThis, _) => {
                let want = if self.pair_is_jpeg(image) { Shown::Jpeg } else { Shown::Raw };
                self.pair_set(&[raw], want, actions);
                if self.pair.open.contains(&raw) {
                    self.pair_close(raw, image);
                }
            }
            _ => {}
        }
    }

    /// Close an opened pair; the photo the user acted on (`image`) or its shown version stays active.
    fn pair_close(&mut self, raw: i64, image: i64) {
        self.pair.open.remove(&raw);
        let tile = self.pair_tile(image);
        if self.active.is_some_and(|a| self.pair_raw(a) == Some(raw)) || self.active == Some(image) {
            self.active = Some(tile);
        }
        // the half that goes out of the list leaves the selection; its tile takes its place
        if let Some((r, j)) = self.pair_halves(raw) {
            for b in [r, j] {
                if b != tile && self.selection.remove(&b) {
                    self.selection.insert(tile);
                }
            }
        }
        self.refilter = true;
        pair_log(&format!("pair-close {}", self.pair_name(tile)));
    }

    /// Set the shown version of the pairs of `raws` (in memory at once, the library in the background); one ⌘Z.
    pub(super) fn pair_set(&mut self, raws: &[i64], shown: Shown, actions: &mut Vec<Action>) {
        let changes: Vec<i64> = raws.iter().copied().filter(|&r| self.pair_shown_version(r) != shown).collect();
        if changes.is_empty() {
            return;
        }
        let before: Vec<(i64, Shown)> = changes.iter().map(|&r| (r, self.pair_shown_version(r))).collect();
        self.pair_put(&changes.iter().map(|&r| (r, shown)).collect::<Vec<_>>());
        let n = changes.len();
        let label = match (shown, n) {
            (Shown::Jpeg, 1) => crate::tr("JPEG gezeigt").to_string(),
            (Shown::Raw, 1) => crate::tr("RAW gezeigt").to_string(),
            (Shown::Jpeg, n) => crate::trf!("JPEG gezeigt ({n} Paare)", n = n),
            (Shown::Raw, n) => crate::trf!("RAW gezeigt ({n} Paare)", n = n),
        };
        self.manage.push(library_manage::Undo::Pair { label: label.clone(), before });
        self.last_was_rating = false;
        actions.push(Action::Selection);
    }

    /// Take these states over: memory, active photo and selection follow the shown versions, the library is written in
    /// the background (also the way back of ⌘Z).
    pub(super) fn pair_put(&mut self, states: &[(i64, Shown)]) {
        for &(raw, s) in states {
            let was = self.pair_halves(raw).map(|(r, j)| if self.pair.jpeg.contains(&raw) { j } else { r });
            match s {
                Shown::Jpeg => self.pair.jpeg.insert(raw),
                Shown::Raw => self.pair.jpeg.remove(&raw),
            };
            pair_log(&format!("pair-shown {} {}", self.pair_name(raw), if s == Shown::Jpeg { "jpeg" } else { "raw" }));
            // a closed pair: the active photo and the selection move to the new shown version
            if let (Some(was), false) = (was, self.pair.open.contains(&raw)) {
                let now = self.pair_tile(raw);
                if self.active == Some(was) {
                    self.active = Some(now);
                }
                if self.selection.remove(&was) {
                    self.selection.insert(now);
                }
            }
        }
        self.refilter = true;
        let states = states.to_vec();
        self.pair.writing += 1;
        let started = self.in_background(
            move |db| library::pair_version::restore(db, &states),
            |b, actions, r| {
                b.pair.writing = b.pair.writing.saturating_sub(1);
                if let Err(e) = r {
                    actions.push(Action::Status(crate::trf!("Gezeigte Fassung nicht gespeichert: {e}", e = e)));
                }
            },
        );
        if !started {
            self.pair.writing = self.pair.writing.saturating_sub(1);
        }
    }

    /// The pairs a command acts on: the selection when the active photo belongs to it, else the active photo (RAWs).
    pub(super) fn pair_targets(&self) -> Vec<i64> {
        let mut seen = HashSet::new();
        self.target().into_iter().filter_map(|b| self.pair_raw(b)).filter(|r| seen.insert(*r)).collect()
    }

    /// ⌥R in the grid: the half behind of an opened pair becomes the shown one; otherwise every target pair switches
    /// to its other version (one ⌘Z).
    pub(super) fn pair_keys(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if !crate::shortcuts::pressed(ctx, "pair_switch") {
            return;
        }
        self.pair_switch(actions);
    }

    /// What ⌥R does (also the test aid).
    pub(super) fn pair_switch(&mut self, actions: &mut Vec<Action>) {
        let Some(active) = self.active else { return };
        if self.pair_behind(active) {
            self.pair_command(PairCmd::ShowThis, active, actions);
            return;
        }
        let targets = self.pair_targets();
        if targets.is_empty() {
            actions.push(Action::Status(crate::tr("Kein RAW+JPEG-Paar ausgewählt").into()));
            return;
        }
        // all to the other version of the active pair (a mixed selection becomes uniform)
        let lead = self.pair_raw(active).unwrap_or(targets[0]);
        let want = if self.pair_shown_version(lead) == Shown::Jpeg { Shown::Raw } else { Shown::Jpeg };
        for r in &targets {
            self.pair.open.remove(r);
        }
        self.pair_set(&targets, want, actions);
    }

    /// Context menu entry of a pair half: "Diese Fassung zeigen" (only for the half behind or a closed pair's other
    /// version is not reachable here: the half must be shown in the grid).
    pub(super) fn pair_menu(&self, ui: &mut egui::Ui, image: i64) -> Option<PairCmd> {
        let mark = self.pair.marks.get(&image)?;
        let behind = matches!(mark, PairMark::Half { shown: false, .. });
        let label = if behind { crate::tr("Diese Fassung zeigen") } else { crate::tr("Beide Fassungen zeigen") };
        let key = if behind { crate::shortcuts::display("pair_switch") } else { String::new() };
        crate::photo_menu_rows::Row::new(lr::Icon::Images, label).key_text(key).show(ui).then_some(if behind { PairCmd::ShowThis } else { PairCmd::Badge })
    }

    /// Section "Paar" of the Info panel for the pair of `raw` (the active photo's): segment "Gezeigte Fassung:
    /// RAW | JPEG"; with several pairs selected it sets every one of them (one ⌘Z).
    pub(super) fn pair_section(&mut self, ui: &mut egui::Ui, raw: i64, actions: &mut Vec<Action>) {
        Section::new("Paar").show(ui, |ui| {
            let targets = self.pair_targets();
            let mixed = targets.iter().any(|&r| self.pair_shown_version(r) != self.pair_shown_version(raw));
            let mut v = if mixed { None } else { Some(self.pair_shown_version(raw)) };
            let tip = lr::with_shortcut("Andere Fassung zeigen", "pair_switch");
            let tips = [tip.as_str(), tip.as_str()];
            let row = lr::SegRow { tips: &tips, ..lr::SegRow::DEFAULT };
            if lr::labeled_segmented(ui, "Gezeigte Fassung", &mut v, &[(Some(Shown::Raw), "RAW"), (Some(Shown::Jpeg), "JPEG")], row) {
                if let Some(s) = v {
                    let targets = if targets.is_empty() { vec![raw] } else { targets.clone() };
                    for r in &targets {
                        self.pair.open.remove(r);
                    }
                    self.pair_set(&targets, s, actions);
                }
            }
            if targets.len() > 1 {
                let text = if mixed { crate::trf!("{n} Paare ausgewählt, verschieden", n = targets.len()) } else { crate::trf!("{n} Paare ausgewählt", n = targets.len()) };
                ui.label(egui::RichText::new(text).small().color(lr::TEXT_DIM()));
            }
        });
    }

    /// The one owner of "which files does an action on these photos concern" (delete, Move to Trash, remove from the
    /// library, move): a closed pair goes as a whole (its tile stands for both files); of an opened pair only the
    /// halves acted on, except for a move, which always takes the whole pair (a pair is defined by sharing its folder,
    /// and moving the RAW takes its camera JPEG along anyway). Order kept, each image once; without pairs (or with
    /// "RAW+JPEG einzeln") the images unchanged.
    pub fn pair_scope(&self, images: &[i64], action: PairAction) -> PairScope {
        let mut s = PairScope::default();
        let mut seen = HashSet::new();
        let mut push = |s: &mut PairScope, b: i64| {
            if seen.insert(b) {
                s.images.push(b);
            }
        };
        let wanted: HashSet<i64> = images.iter().copied().collect();
        let mut pairs_seen = HashSet::new();
        for &b in images {
            push(&mut s, b);
            let Some(raw) = self.pair_raw(b) else { continue };
            let Some((r, j)) = self.pair_halves(raw) else { continue };
            if !pairs_seen.insert(raw) {
                continue;
            }
            let open = self.pair.open.contains(&raw);
            let both = wanted.contains(&r) && wanted.contains(&j);
            if open && !both && action != PairAction::Move {
                // an opened pair: only the half acted on, its partner stays
                if b == j {
                    s.jpeg_alone += 1;
                    s.keep.push(r);
                } else {
                    s.raw_alone += 1;
                    s.keep.push(j);
                }
                continue;
            }
            push(&mut s, r);
            push(&mut s, j);
            s.whole += 1;
        }
        s
    }

    /// The tiles that stand for these images in the grid: of a closed pair its shown version, of an opened pair both
    /// halves; other images themselves (each once, order kept).
    pub(super) fn pair_tiles(&self, images: &[i64]) -> Vec<i64> {
        let mut seen = HashSet::new();
        let mut v = Vec::new();
        for &b in images {
            let open = self.pair_raw(b).filter(|r| self.pair.open.contains(r)).and_then(|r| self.pair_halves(r));
            let tiles = match open {
                Some((r, j)) => vec![r, j],
                None => vec![self.pair_tile(b)],
            };
            v.extend(tiles.into_iter().filter(|t| seen.insert(*t)));
        }
        v
    }

    /// File name of `image` (traces).
    fn pair_name(&self, image: i64) -> String {
        self.index.get(&image).map(|&i| self.rows[i].name.clone()).unwrap_or_default()
    }

    /// Shown versions read with the rows: taken over unless a write of this view is still on its way.
    pub(super) fn pair_loaded(&mut self, jpeg: HashSet<i64>) {
        if self.pair.writing == 0 {
            self.pair.jpeg = jpeg;
        }
        self.pair_adopt_marks();
    }

    /// Once per library (after the first load): camera JPEGs with marks of their own give them to their RAW
    /// (`library::pair_version::adopt_jpeg_marks`), in the background; the grid reads again when something changed.
    fn pair_adopt_marks(&mut self) {
        // only with pairs in the library (nothing to take over otherwise; a later load with pairs starts it)
        if self.pair.adopt_started || !self.rows.iter().any(|z| z.jpeg_for.is_some()) {
            return;
        }
        self.pair.adopt_started = true;
        self.in_background_bulk(library::pair_version::adopt_jpeg_marks, |b, _, r| match r {
            Ok(0) => {}
            Ok(n) => {
                engine::log(&format!("pairs: marks of {n} camera JPEG(s) taken over by their RAW"));
                b.reload();
            }
            Err(e) => engine::log(&format!("pairs: taking over camera JPEG marks failed: {e}")),
        });
    }
}

/// Test aid `GRAINEO_PAIR_TRACE=1` (with `GRAINEO_DATA_DIR`): badges drawn (name, text, rect) and changes of pairs
/// to stderr, for clicks with `GRAINEO_INPUT` and checks of the order.
pub(super) fn pair_trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("GRAINEO_DATA_DIR").is_some() && std::env::var("GRAINEO_PAIR_TRACE").is_ok_and(|v| v == "1"))
}

fn pair_log(line: &str) {
    if pair_trace() {
        eprintln!("{line}");
    }
}

/// A badge once per change of its place or text (not every frame).
fn trace_badge(z: &Row, mark: PairMark, r: egui::Rect) {
    static LAST: Mutex<Option<HashMap<i64, String>>> = Mutex::new(None);
    let line = format!("pair-badge {} {} @{:.0},{:.0}", z.name, mark.look().0, r.center().x, r.center().y);
    let mut g = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    if m.get(&z.image) != Some(&line) {
        eprintln!("{line}");
        m.insert(z.image, line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use library::series::{Kind as StackKind, Stack};

    #[test]
    fn badge_texts_say_which_version_counts() {
        assert_eq!(PairMark::Closed { jpeg: false }.look(), ("R+J", false));
        assert_eq!(PairMark::Closed { jpeg: true }.look(), ("J+R", true));
        assert_eq!(PairMark::Half { jpeg: true, shown: true }.look(), ("J", true));
        assert_eq!(PairMark::Half { jpeg: false, shown: false }.look(), ("R", false));
    }

    /// Rows: (image, name, with camera JPEG); the JPEG of image n is n + 100, rows in capture order.
    fn rows(raws: &[(i64, &str, bool)]) -> Vec<Row> {
        let mut v = Vec::new();
        for &(image, name, jpeg) in raws {
            let capture = Some(format!("2026-12-05T10:00:{image:02}"));
            v.push(Row { image, file: image, folder: 1, name: format!("{name}.RAF"), format: "RAF".into(), capture: capture.clone(), ..Row::default() });
            if jpeg {
                v.push(Row { image: image + 100, file: image + 100, folder: 1, name: format!("{name}.JPG"), format: "JPG".into(), capture, ..Row::default() });
            }
        }
        library::db::mark_pairs(&mut v);
        v
    }

    fn library_with(rows: Vec<Row>, stacks: Vec<Stack>) -> LibraryView {
        let ctx = egui::Context::default();
        let mut l = LibraryView::new(&ctx);
        // no library behind the rows (writes of the shown version go nowhere, see `pair_put`)
        l.db = None;
        l.stack = true;
        l.sort_order = SortOrder::Name;
        l.index = rows.iter().enumerate().map(|(i, z)| (z.image, i)).collect();
        l.rows = Arc::new(rows);
        l.series.set(stacks);
        l.refilter = true;
        l.apply_filter();
        l
    }

    fn stack(id: i64, images: Vec<i64>, collapsed: bool) -> Stack {
        Stack { id, kind: StackKind::Series, origin: "auto".into(), cover: Some(images[0]), cover_by_user: false, collapsed, reviewed: None, reason: Default::default(), day: None, images, ordered: false }
    }

    /// The grid after filtering: (name, pair badge, series number) per tile.
    fn grid(l: &mut LibraryView) -> Vec<(String, String, String)> {
        l.refilter = true;
        l.apply_filter();
        l.visible
            .iter()
            .map(|&i| {
                let z = &l.rows[i];
                let badge = l.pair.marks.get(&z.image).map_or("", |m| m.look().0).to_string();
                let number = l.series.marks.get(&z.image).map(|m| if m.collapsed { m.total.to_string() } else { format!("{}/{}", m.pos, m.total) }).unwrap_or_default();
                (z.name.clone(), badge, number)
            })
            .collect()
    }

    fn t(name: &str, badge: &str, number: &str) -> (String, String, String) {
        (name.into(), badge.into(), number.into())
    }

    #[test]
    fn a_pair_is_one_tile_of_its_shown_version_and_opens_beside_itself() {
        let mut l = library_with(rows(&[(1, "A", false), (2, "B", true), (3, "C", true)]), Vec::new());
        assert_eq!(grid(&mut l), [t("A.RAF", "", ""), t("B.RAF", "R+J", ""), t("C.RAF", "R+J", "")], "single file: no badge");
        let mut a = Vec::new();
        // JPEG shown: name and badge change, the RAW leaves the list
        l.pair_set(&[3], Shown::Jpeg, &mut a);
        assert_eq!(grid(&mut l), [t("A.RAF", "", ""), t("B.RAF", "R+J", ""), t("C.JPG", "J+R", "")]);
        // a click on the badge opens the pair: the RAW stands right beside it, behind (grey)
        l.pair_command(PairCmd::Badge, 103, &mut a);
        assert_eq!(grid(&mut l), [t("A.RAF", "", ""), t("B.RAF", "R+J", ""), t("C.JPG", "J", ""), t("C.RAF", "R", "")]);
        assert!(l.pair_behind(3) && !l.pair_behind(103));
        // the arrow keys walk through both halves (they follow the list)
        let names: Vec<i64> = l.visible.iter().map(|&i| l.rows[i].image).collect();
        assert_eq!(names, [1, 2, 103, 3]);
        // a click on the grey badge: the RAW counts again and the pair closes; the photo clicked stays active
        l.active = Some(3);
        l.pair_command(PairCmd::Badge, 3, &mut a);
        assert_eq!(grid(&mut l), [t("A.RAF", "", ""), t("B.RAF", "R+J", ""), t("C.RAF", "R+J", "")]);
        assert_eq!((l.active, l.pair_shown_version(3)), (Some(3), Shown::Raw));
        // ⌘Z (one step each) brings the JPEG back
        assert!(l.manage_undo());
        assert_eq!(grid(&mut l)[2], t("C.JPG", "J+R", ""));
        assert_eq!(l.active, Some(103), "the active photo follows its pair's shown version");
        // "RAW+JPEG einzeln": every file a tile of its own, no badges
        l.stack = false;
        assert_eq!(grid(&mut l).iter().map(|x| x.1.as_str()).collect::<String>(), "");
        assert_eq!(grid(&mut l).len(), 5);
    }

    #[test]
    fn alt_r_switches_every_selected_pair_with_one_undo() {
        let mut l = library_with(rows(&[(1, "A", true), (2, "B", true), (3, "C", false)]), Vec::new());
        let mut a = Vec::new();
        l.active = Some(1);
        l.selection = HashSet::from([1, 2, 3]);
        l.pair_switch(&mut a);
        assert_eq!(grid(&mut l), [t("A.JPG", "J+R", ""), t("B.JPG", "J+R", ""), t("C.RAF", "", "")]);
        assert_eq!(l.active, Some(101));
        assert_eq!(l.selection, HashSet::from([101, 102, 3]), "the selection follows the shown versions");
        assert!(l.manage_undo());
        assert_eq!(grid(&mut l), [t("A.RAF", "R+J", ""), t("B.RAF", "R+J", ""), t("C.RAF", "", "")]);
        assert!(!l.manage_undo(), "one step for all pairs");
        // nothing to switch: says so
        l.active = Some(3);
        l.selection.clear();
        let mut a = Vec::new();
        l.pair_switch(&mut a);
        assert!(matches!(a.as_slice(), [Action::Status(_)]));
    }

    #[test]
    fn a_series_shows_pair_badges_only_when_open_and_keeps_the_place() {
        // series: A (+JPEG), B, C (+JPEG); the grouping puts both files of a shot into the stack
        let r = rows(&[(1, "A", true), (2, "B", false), (3, "C", true)]);
        let mut l = library_with(r, vec![stack(1, vec![1, 101, 2, 3, 103], true)]);
        assert_eq!(grid(&mut l), [t("A.RAF", "", "3")], "collapsed: only the series number");
        l.series.stacks[0].collapsed = false;
        assert_eq!(grid(&mut l), [t("A.RAF", "R+J", "1/3"), t("B.RAF", "", "2/3"), t("C.RAF", "R+J", "3/3")]);
        let mut a = Vec::new();
        l.pair_set(&[3], Shown::Jpeg, &mut a);
        // (the badge clicked is the one drawn: after the list showed the JPEG)
        grid(&mut l);
        l.pair_command(PairCmd::Badge, 103, &mut a);
        assert_eq!(grid(&mut l), [t("A.RAF", "R+J", "1/3"), t("B.RAF", "", "2/3"), t("C.JPG", "J", "3/3"), t("C.RAF", "R", "3/3")], "the half beside takes the same place");
        // the group ends after the second half
        assert!(!l.series.marks[&103].last && l.series.marks[&3].last);
        // a stack bundled from a selection holds only the RAW: the shown JPEG still belongs to it
        let r = rows(&[(1, "A", true), (2, "B", false)]);
        let mut l = library_with(r, vec![stack(2, vec![1, 2], false)]);
        l.pair_set(&[1], Shown::Jpeg, &mut a);
        assert_eq!(grid(&mut l), [t("A.JPG", "J+R", "1/2"), t("B.RAF", "", "2/2")]);
        assert_eq!(l.series.of(101), Some(0));
    }

    #[test]
    fn actions_take_a_closed_pair_as_a_whole_and_an_opened_one_by_its_halves() {
        // A (+JPEG), B (+JPEG), C alone; the JPEG of B is shown
        let mut l = library_with(rows(&[(1, "A", true), (2, "B", true), (3, "C", false)]), Vec::new());
        let mut a = Vec::new();
        l.pair_set(&[2], Shown::Jpeg, &mut a);
        grid(&mut l);
        for action in [PairAction::Delete, PairAction::Remove, PairAction::Move] {
            // closed: the tile (RAW or shown JPEG) stands for both files
            let s = l.pair_scope(&[1], action);
            assert_eq!((s.images.clone(), s.whole, s.pictures()), (vec![1, 101], 1, 1), "{action:?}");
            assert_eq!(s.lines(), vec!["2 Dateien: RAW und Kamera-JPEG".to_string()]);
            assert_eq!(s.note().as_deref(), Some("RAW und Kamera-JPEG"));
            let s = l.pair_scope(&[102], action);
            assert_eq!(s.images, vec![102, 2], "the shown JPEG takes its RAW along ({action:?})");
            // multiple selection: each pair whole, a single file alone
            let s = l.pair_scope(&[1, 102, 3], action);
            assert_eq!((s.images.clone(), s.whole, s.pictures()), (vec![1, 101, 102, 2, 3], 2, 3));
            assert_eq!(s.lines(), vec!["2 RAW+JPEG-Paare: je RAW und Kamera-JPEG (4 Dateien)".to_string()]);
            assert_eq!(s.note().as_deref(), Some("2 RAW+JPEG-Paare"));
        }
        // opened: only the half acted on (delete, remove); a move keeps the pair together
        l.pair_command(PairCmd::Badge, 102, &mut a);
        grid(&mut l);
        let s = l.pair_scope(&[2], PairAction::Delete);
        assert_eq!((s.images.clone(), s.whole, s.raw_alone, s.keep.clone()), (vec![2], 0, 1, vec![102]));
        assert_eq!(s.lines(), vec!["Nur das RAW – das Kamera-JPEG bleibt".to_string()]);
        assert_eq!(s.note().as_deref(), Some("nur das RAW, das Kamera-JPEG bleibt"));
        let s = l.pair_scope(&[102], PairAction::Remove);
        assert_eq!((s.images.clone(), s.jpeg_alone, s.keep.clone()), (vec![102], 1, vec![2]));
        assert_eq!(s.lines(), vec!["Nur das Kamera-JPEG – das RAW bleibt".to_string()]);
        let s = l.pair_scope(&[102, 2], PairAction::Delete);
        assert_eq!((s.images.clone(), s.whole), (vec![102, 2], 1), "both halves marked: the whole pair");
        let s = l.pair_scope(&[102], PairAction::Move);
        assert_eq!(s.images, vec![102, 2]);
        // "RAW+JPEG einzeln": every file on its own, as before 1.9
        l.stack = false;
        let s = l.pair_scope(&[1], PairAction::Delete);
        assert_eq!(s.note(), None);
        assert_eq!((s.images, s.whole), (vec![1], 0));
    }

    #[test]
    fn a_whole_collapsed_series_selects_its_pairs_as_shown() {
        // series A (+JPEG, JPEG shown), B, C (+JPEG, opened)
        let r = rows(&[(1, "A", true), (2, "B", false), (3, "C", true)]);
        let mut l = library_with(r, vec![stack(1, vec![1, 101, 2, 3, 103], true)]);
        let mut a = Vec::new();
        l.pair_set(&[1], Shown::Jpeg, &mut a);
        l.pair.open.insert(3);
        grid(&mut l);
        // the hidden members as the series question collects them (folded JPEGs left out): the tiles of the grid
        assert_eq!(l.pair_tiles(&[1, 2, 3]), vec![101, 2, 3, 103]);
        // and the action then takes both files of the closed pair, the opened one's two marked halves
        let s = l.pair_scope(&l.pair_tiles(&[1, 2, 3]), PairAction::Delete);
        assert_eq!((s.images, s.whole), (vec![101, 1, 2, 3, 103], 2));
    }

    #[test]
    fn the_pair_is_filtered_by_its_raw_and_rated_together() {
        let mut l = library_with(rows(&[(1, "A", true), (2, "B", false)]), Vec::new());
        let mut a = Vec::new();
        l.pair_set(&[1], Shown::Jpeg, &mut a);
        // a rating on the shown JPEG is the pair's: both rows carry it
        l.active = Some(101);
        let new = l.rate_images(&[101], Some(4), None, None);
        assert_eq!(new.len(), 2);
        assert!(l.rows.iter().filter(|z| z.image == 1 || z.image == 101).all(|z| z.stars == 4));
        // a collection holding the JPEG: the pair is in it (shown as its JPEG)
        l.source = Source::Collection(7);
        l.source_ids = Some(HashSet::from([101]));
        assert_eq!(grid(&mut l), [t("A.JPG", "J+R", "")]);
        l.source_ids = Some(HashSet::from([1]));
        assert_eq!(grid(&mut l), [t("A.JPG", "J+R", "")], "or its RAW");
    }
}
