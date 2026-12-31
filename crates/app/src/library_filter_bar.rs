//! Filter block above the library grid (1.7, design "Bibliothek"): a surface of its own with
//!
//! - Row 1 ([`lr::FILTER_ROW1_H`]): search field ([`SEARCH_W`], fields like `lens:`, meaning search, "?"), the button
//!   FILTER with the number of active filters and a caret, then – while row 2 is closed – the active filters as chips
//!   (each with ×; from four filters on two chips and "+N", which opens row 2), at the right reset (all filters),
//!   slideshow and the switch Raster | Vergleichen. A special source ("Ähnlich zu …", "Duplikate") and, while
//!   searching in a folder, where the search runs, stay as chips in front in either state.
//! - Row 2 ([`lr::FILTER_ROW2_H`], no rule above it), opened and closed by the button or ⇧F: flags, minimum stars,
//!   labels, kind (photos / videos / both), file type (RAW / JPEG / all), RAW+JPEG, HDR, at the right sort order and direction.
//! - Below row 2, while open: the metadata columns of the app (camera, lens, ISO, format … with search and counts).
//! - The bottom bar of the grid ([`LibraryView::bottom_bar`]): place and count, preview size, turn.

use super::*;
use crate::merge_kind::Kind;

/// Width of the search field (design).
pub(crate) const SEARCH_W: f32 = 180.0;
/// Narrowest search field (narrow centre, see `filter_bar`).
const SEARCH_MIN: f32 = 96.0;
/// Width of the slideshow button left of the view switch.
const PLAY_W: f32 = lr::ICON_BUTTON;
/// Height of a control in the rows of the filter block (design 28).
pub(crate) const CTRL_H: f32 = 28.0;
/// Narrowest width of the sort button in row 1 (order name in capitals and caret, like the FILTER button); it grows to
/// the widest fixed order name of the language, see [`sort_button_width`].
const SORT_BUTTON_MIN_W: f32 = 112.0;
/// Widest sort button.
const SORT_BUTTON_MAX_W: f32 = 180.0;
/// Width of the sort button now (set once per frame from the names of the fixed orders, so it does not jump when the
/// order or the source changes).
static SORT_BUTTON_NOW: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(SORT_BUTTON_MIN_W.to_bits());
fn sort_button_w() -> f32 {
    f32::from_bits(SORT_BUTTON_NOW.load(Ordering::Relaxed))
}
/// Sort button width for the widths of the order names in capitals: name, margin 10 left, gap 6, caret 10 + margin 10.
pub(super) fn sort_button_width(name_widths: &[f32]) -> f32 {
    let widest = name_widths.iter().copied().fold(0.0, f32::max);
    (widest + 10.0 + 6.0 + 20.0).clamp(SORT_BUTTON_MIN_W, SORT_BUTTON_MAX_W)
}
/// Width of the compact sort button (caret only, the order as tooltip) in a narrow centre.
const SORT_COMPACT_BUTTON_W: f32 = 28.0;
/// Gap between the sort button and its direction arrow (as between FILTER and reset).
const SORT_ARROW_GAP: f32 = 2.0;
/// Width of the sort order (button and direction) in row 1.
fn sort_w() -> f32 {
    sort_button_w() + SORT_ARROW_GAP + lr::ICON_BUTTON
}
/// The sort order when the centre is too narrow for [`sort_w`] (after the search field and ✦ ▷ gave way).
const SORT_COMPACT_W: f32 = SORT_COMPACT_BUTTON_W + SORT_ARROW_GAP + lr::ICON_BUTTON;
/// Gap between the groups at the right of row 1: ✦ ▷ · sort order · view switch.
const RIGHT_GAP: f32 = 10.0;
/// Cell widths of the quick-filter groups in row 2: flags, stars, labels, kind, RAW+JPEG/HDR/focus stacks.
const FLAG_CELLS: [f32; 3] = [28.0; 3];
const STAR_CELLS: [f32; 5] = [22.0; 5];
const LABEL_CELLS: [f32; 5] = [22.0; 5];
const KIND_CELLS: [f32; 3] = [28.0; 3];
const STACK_CELLS: [f32; 3] = [28.0, 38.0, 56.0];
/// File type: RAW, JPEG, other, all (text cells; "Andere"/"Alle" translated, so a little wider).
const FILE_CELLS: [f32; 4] = [38.0, 40.0, 56.0, 50.0];
/// The kinds of merged photos with their filter bits, in the order of their cells.
pub(super) const MERGED_KINDS: [(u8, Kind); 2] = [(MERGED_HDR, Kind::Hdr), (MERGED_FOCUS, Kind::Focus)];
/// Widths of the quick-filter groups in row 2 (cells plus the padding of the group).
const QUICK_GROUPS: [f32; 6] = [
    lr::seg_cells_width(&FLAG_CELLS),
    lr::seg_cells_width(&STAR_CELLS),
    lr::seg_cells_width(&LABEL_CELLS),
    lr::seg_cells_width(&KIND_CELLS),
    lr::seg_cells_width(&FILE_CELLS),
    lr::seg_cells_width(&STACK_CELLS),
];
/// Gap between the groups of row 2.
const GROUP_GAP: f32 = 6.0;
/// Chips: height and gap.
const CHIP_H: f32 = 22.0;
const CHIP_GAP: f32 = 4.0;
/// Cells of the selection actions in the bottom bar.
const ACTION_W: f32 = lr::ICON_BUTTON;
const ACTION_H: f32 = lr::ICON_BUTTON;
/// Narrowest place name of the bottom bar worth showing (a few letters and the ellipsis).
const MIN_PLACE_W: f32 = 28.0;

/// Row 2 for a width, relative to its top left.
pub(super) struct QuickLayout {
    /// places of the groups
    pub groups: Vec<egui::Pos2>,
    /// "Meine Filter" at the right end of the first line; [`my_filters::ICON_W`] wide when there is no room for a name
    pub my_filters: egui::Rect,
    pub height: f32,
}

/// Groups flow left to right and start a new line when the next one does not fit. Lines are [`lr::FILTER_ROW2_H`]
/// high, the groups ([`CTRL_H`]) centred in them. The button "Meine Filter" shows a name where that costs no line.
pub(super) fn quick_layout(width: f32) -> QuickLayout {
    let line = lr::FILTER_ROW2_H;
    let inset = (line - CTRL_H) / 2.0;
    let flow = |button: f32| {
        let (mut x, mut y) = (0.0, 0.0);
        let mut groups = Vec::with_capacity(QUICK_GROUPS.len());
        for w in QUICK_GROUPS {
            let room = if y > 0.0 { width } else { width - button - GROUP_GAP };
            if x > 0.0 && x + w > room {
                x = 0.0;
                y += line;
            }
            groups.push(egui::pos2(x, y + inset));
            x += w + GROUP_GAP;
        }
        (groups, y + line)
    };
    let small = flow(my_filters::ICON_W);
    let named = flow(my_filters::BUTTON_W);
    let (w, (groups, height)) = if named.1 <= small.1 { (my_filters::BUTTON_W, named) } else { (my_filters::ICON_W, small) };
    let left = (width - w).max(QUICK_GROUPS[0] + GROUP_GAP);
    QuickLayout { groups, my_filters: egui::Rect::from_min_size(egui::pos2(left, inset), egui::vec2(w, CTRL_H)), height }
}

/// What row 1 shows at the right and how wide its search field is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Row1Plan {
    pub search_w: f32,
    /// "Beste Fotos" ✦ and slideshow ▷ (they give way in a narrow centre; shortcut and menu stay)
    pub tools: bool,
    /// width of the sort order: [`sort_w`] or [`SORT_COMPACT_W`] (it never goes away)
    pub sort_w: f32,
    /// the view switch as symbols instead of words
    pub view_icons: bool,
    /// width of the view switch in that form
    pub view_w: f32,
}

/// Width of ✦ ▷ with the gap to the sort order.
const TOOLS_W: f32 = lr::ICON_BUTTON + 2.0 + PLAY_W + RIGHT_GAP;

/// Row 1 for `width`: `left` = FILTER, reset and their gaps, `view_text`/`view_icons` = the view switch as words or
/// symbols. In a narrow centre the parts give way in this order: the search field shrinks to [`SEARCH_MIN`], the view
/// switch turns to symbols (same function, same place, ≈ 90 pt), ✦ ▷ go (shortcut and menu stay), the sort order
/// turns compact, the search field becomes its magnifier. The sort order and the view switch always stay.
pub(super) fn row1_plan(width: f32, left: f32, view_text: f32, view_icons: f32) -> Row1Plan {
    let cap = SEARCH_W.min(width * 0.4);
    let min = SEARCH_MIN.min(cap);
    let full = sort_w();
    let steps = [(false, true, full), (true, true, full), (true, false, full), (true, false, SORT_COMPACT_W)];
    for (icons, tools, sort_w) in steps {
        let view_w = if icons { view_icons } else { view_text };
        let room = width - left - view_w - RIGHT_GAP - sort_w - if tools { TOOLS_W } else { 0.0 };
        if room >= min {
            return Row1Plan { search_w: cap.min(room), tools, sort_w, view_icons: icons, view_w };
        }
    }
    let room = width - left - view_icons - RIGHT_GAP - SORT_COMPACT_W;
    Row1Plan { search_w: cap.min(room).max(CTRL_H), tools: false, sort_w: SORT_COMPACT_W, view_icons: true, view_w: view_icons }
}

/// Search text as one self-contained part of a rule: an "or" word at the start or end (typed half-way, "foo |") would
/// join the neighbouring part of the rule to an "or" and change what the rule finds, and an open quotation mark would
/// swallow the parts after it.
pub(super) fn rule_text(text: &str) -> String {
    let is_or = |w: &str| matches!(w, "|" | "OR" | "ODER");
    let mut t = text.trim();
    loop {
        let before = t;
        if let Some(w) = t.split_whitespace().next_back().filter(|w| is_or(w)) {
            t = t[..t.len() - w.len()].trim_end();
        }
        if let Some(w) = t.split_whitespace().next().filter(|w| is_or(w)) {
            t = t[w.len()..].trim_start();
        }
        if t == before {
            break;
        }
    }
    let mut out = t.to_string();
    if out.matches('"').count() % 2 == 1 {
        out.push('"');
    }
    out
}

/// Quick filters as rule terms: flags and labels as alternatives (`flag:picked | flag:none`), stars as a minimum.
pub(super) fn quick_rule(flags: u8, stars_min: u8, labels: u8) -> Vec<String> {
    let mut out = Vec::new();
    let f: Vec<&str> = [(FLAG_PICKED, "flag:picked"), (FLAG_NONE, "flag:none"), (FLAG_REJECTED, "flag:rejected")].iter().filter(|(b, _)| flags & b != 0).map(|(_, t)| *t).collect();
    if !f.is_empty() {
        out.push(f.join(" | "));
    }
    if stars_min != 0 {
        out.push(format!("rating:>={stars_min}"));
    }
    let l: Vec<String> = ["red", "yellow", "green", "blue", "purple"].iter().enumerate().filter(|(i, _)| labels & (1 << (i + 1)) != 0).map(|(_, n)| format!("label:{n}")).collect();
    if !l.is_empty() {
        out.push(l.join(" | "));
    }
    out
}

/// Which chips fit into `room` (widths of the chips in order, gap [`CHIP_GAP`], "+N" needs `more_w`): the number
/// of chips shown; the rest is counted in "+N".
pub(super) fn chips_fitting(widths: &[f32], room: f32, more_w: f32) -> usize {
    let mut used = 0.0;
    for (i, w) in widths.iter().enumerate() {
        let reserve = if i + 1 < widths.len() { more_w } else { 0.0 };
        if used + w + reserve > room {
            return i;
        }
        used += w + CHIP_GAP;
    }
    widths.len()
}

/// How many filter chips row 1 shows of `n` (design: from four on two, the rest in "+N"), at most `fitting`.
pub(super) fn chips_shown_of(n: usize, fitting: usize) -> usize {
    (if n > 3 { 2 } else { n }).min(fitting)
}

/// What the × of a filter chip removes.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum ChipAct {
    Flag(u8),
    Stars,
    Label(u8),
    /// a kind of merged photos
    Merged(u8),
    FileType,
    Column(&'static str),
}

/// One active filter as a chip: text, colour swatch (labels), what × removes.
#[derive(Clone, Debug)]
pub(super) struct FilterChip {
    pub text: String,
    /// The chosen values of a metadata column (the rest of `text` after its title), for [`crate::filter_notice`].
    pub value: Option<String>,
    pub swatch: Option<Color32>,
    pub act: ChipAct,
}

impl LibraryView {
    pub(super) fn filter_bar(&mut self, ui: &mut egui::Ui) {
        let before = self.filter.clone();
        let sort_before = self.sort_order;
        let id = egui::Id::unique("bib-suchfeld");
        let width = self.centre_width.min(ui.available_width());
        // ⌘F: into the search field
        if crate::shortcuts::pressed(ui.ctx(), "search") || search_suggest::TEST_FOCUS.swap(false, Ordering::Relaxed) {
            ui.memory_mut(|m| m.request_focus(id));
        }
        let (row1, _) = ui.allocate_exact_size(egui::vec2(width, lr::FILTER_ROW1_H), egui::Sense::hover());
        let cy = row1.center().y;
        let at = |x: f32, w: f32| egui::Rect::from_min_size(egui::pos2(x, cy - CTRL_H / 2.0), egui::vec2(w, CTRL_H));
        let child = |ui: &mut egui::Ui, r: egui::Rect| ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center)));
        // left: what is shown (search, FILTER, reset, chips); right: how it is shown and what to do with it
        // (✦ ▷ · sort order · view switch). A narrow centre: see `row1_plan`.
        let chips = self.filter_chips();
        let fw = self.filter_button_width(ui, chips.len());
        let filtering = !chips.is_empty() || self.filtering();
        let reset_w = if filtering { 2.0 + lr::ICON_BUTTON } else { 0.0 };
        let view_text = lr::seg_cells_width(&self.view_switch_cells(ui));
        self.measure_sort_button(ui);
        let plan = row1_plan(width, 8.0 + fw + 8.0 + reset_w, view_text, lr::seg_cells_width(&super::library_compare::VIEW_ICON_CELLS));
        let view_w = plan.view_w;
        // search field
        let search = at(row1.left(), plan.search_w);
        self.search_field(&mut child(ui, search), id, search.width());
        // FILTER button
        let button = at(search.right() + 8.0, fw);
        self.filter_button(&mut child(ui, button), button, &chips);
        // right end: view switch
        let view = at(row1.right() - view_w, view_w);
        if self.view_switch(&mut child(ui, view), false, plan.view_icons) == Some(true) {
            // one photo of a series: the whole series (as N); a selection: as it is
            self.request_compare(self.button_series(), None);
        }
        // sort order and direction
        let sort = at(view.left() - RIGHT_GAP - plan.sort_w, plan.sort_w);
        self.sort_controls(&mut child(ui, sort), sort, plan.sort_w < sort_w());
        let mut chips_right = sort.left() - RIGHT_GAP;
        if plan.tools {
            let play = at(chips_right - PLAY_W, PLAY_W);
            if lr::icon_button_sized(&mut child(ui, play), lr::Icon::Play, false, &lr::with_shortcut("Diashow", "slideshow"), egui::vec2(lr::ICON_BUTTON, CTRL_H), 15.0) {
                crate::slideshow::request();
            }
            // "Beste Fotos" for the view shown (library_best.rs)
            let best = at(play.left() - 2.0 - lr::ICON_BUTTON, lr::ICON_BUTTON);
            // a viewed folder has no library entries to score: greyed with the reason, like its context menu entry
            let viewing = matches!(self.source, Source::Browse(_));
            let mut b = child(ui, best);
            b.add_enabled_ui(!viewing, |ui| {
                if lr::icon_button_sized(ui, lr::Icon::Sparkle, self.source == Source::Best, crate::tr("Beste Fotos finden (Auswahl, sonst die Ansicht)"), egui::vec2(lr::ICON_BUTTON, CTRL_H), 15.0) && self.source != Source::Best {
                    self.best_request(None);
                    self.want_grid(true);
                }
            });
            if viewing {
                let probe = ui.interact(best, ui.id().with("best-needs-library"), egui::Sense::hover());
                lr::hover_tip(ui, &probe, &super::view_folder_guard::reason());
            }
            chips_right = best.left() - 6.0;
        }
        // "reset" right after the FILTER button (only while something filters): it belongs to the filters and moves
        // with the button when its badge grows
        let mut chips_left = button.right() + 8.0;
        if filtering {
            let reset = at(button.right() + 2.0, lr::ICON_BUTTON);
            if lr::icon_button_sized(&mut child(ui, reset), lr::Icon::ArrowArcLeft, false, crate::tr("Alle Filter aufheben"), egui::vec2(lr::ICON_BUTTON, CTRL_H), 15.0) {
                self.reset_all_filters();
            }
            chips_left = reset.right() + 6.0;
        }
        // chips between the reset button (or FILTER) and the right group
        let region = egui::Rect::from_min_max(egui::pos2(chips_left, cy - CHIP_H / 2.0), egui::pos2(chips_right.max(chips_left), cy + CHIP_H / 2.0));
        self.row1_chips(ui, region, &chips, id);
        // ⇧F (and the button): row 2 with the metadata columns below it
        // empty library: nothing to filter, only the search and the FILTER button. A viewed folder counts (issue #46:
        // with only a viewed folder and an empty library the filters did not open at all). The quick filters, the
        // sort order and the metadata columns work on the rows shown; a viewed folder's header data is read while the
        // columns are open (`view_exif.rs`), so they work in the browser version without the catalogue too
        if self.columns_open && !self.rows.is_empty() {
            self.quick_row(ui, width);
            self.best_line(ui, width);
            self.facets_panel(ui);
            ui.add_space(4.0);
        } else if self.source == Source::Best {
            // "Beste Fotos" keeps its line also with FILTER closed: the scorer, Top N and why nothing shows
            self.best_line(ui, width);
            ui.add_space(4.0);
        }
        // sorted by a text field while the library still reads the photos' texts: says so
        self.field_sort_notice(ui);
        if self.filter != before || self.sort_order != sort_before {
            // Typing alone does not rebuild the grid, the search runs in the background
            let only_text = Filter { text: self.filter.text.clone(), ..before.clone() } == self.filter && self.sort_order == sort_before;
            if only_text {
                self.search_typed();
            } else {
                self.refilter = true;
            }
        }
    }

    /// Search field `field_w` wide ([`CTRL_H`] high, design): [`lr::WINDOW`] ground, a frame only while it holds text
    /// or the focus; magnifier on the left; on the right, inside the frame, the "?" for the syntax and left of it the ×
    /// to clear; the text never runs under them. Placeholder just "Suche", suggestions for the token under the cursor
    /// as an overlay below it.
    fn search_field(&mut self, ui: &mut egui::Ui, id: egui::Id, field_w: f32) {
        let suggestions = if ui.memory(|m| m.has_focus(id)) {
            let cursor = search_suggest::cursor_byte(ui.ctx(), id, &self.filter.text);
            self.suggestions(&ui.ctx().clone(), cursor)
        } else {
            Vec::new()
        };
        if !suggestions.is_empty() {
            ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                    self.suggestion = (self.suggestion + 1).min(suggestions.len());
                }
                if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                    self.suggestion = self.suggestion.saturating_sub(1);
                }
            });
        } else {
            self.suggestion = 0;
        }
        let (frame, frame_resp) = ui.allocate_exact_size(egui::vec2(field_w, CTRL_H), egui::Sense::hover());
        let focus = ui.memory(|m| m.has_focus(id));
        let empty = self.filter.text.is_empty();
        let stroke = if focus || !empty { egui::Stroke::new(1.0, lr::FIELD_STROKE()) } else { egui::Stroke::NONE };
        ui.painter().rect(frame, lr::RADIUS_INNER, lr::FIELD_FILL(), stroke, egui::StrokeKind::Inside);
        let loupe = egui::pos2(frame.left() + 13.0, frame.center().y - 1.0);
        let lf = egui::Stroke::new(1.2, if focus { lr::TEXT() } else { lr::TEXT_DIM() });
        ui.painter().circle_stroke(loupe, 4.0, lf);
        ui.painter().line_segment([loupe + egui::vec2(3.0, 3.0), loupe + egui::vec2(6.5, 6.5)], lf);
        // "?" right-aligned inside the field: syntax and suggestions explained in a card
        // (a field shrunk to its magnifier in a very narrow bar keeps only the magnifier and the text: no "?", no ×)
        let narrow = field_w < 84.0;
        let help = egui::Rect::from_center_size(egui::pos2(frame.right() - 4.0 - 8.0, frame.center().y), egui::vec2(16.0, 16.0));
        if !narrow {
            let mut help_ui = ui.new_child(egui::UiBuilder::new().max_rect(help).layout(egui::Layout::left_to_right(egui::Align::Center)));
            crate::help::info(&mut help_ui, "suche", "Suche", &crate::help::SEARCH);
        }
        // a search for what only the catalogue knows, and there is none (viewed folder, browser): say so, never just empty
        // and while the headers the search reads are still being read, the hits are not all there yet
        let hint_text = if self.search_catalog_missing {
            Some(crate::tr("Nur Dateifelder"))
        } else if self.view_exif_reading_for_search() {
            Some(crate::tr("wird gelesen …"))
        } else {
            None
        };
        let hint = hint_text.filter(|_| !empty && !narrow).map(|t| ui.painter().layout_no_wrap(t.to_string(), egui::FontId::proportional(lr::UI_SIZE - 1.0), lr::TEXT_DIM()));
        let right_pad = if narrow { 2.0 } else if empty { 24.0 } else { 42.0 } + hint.as_ref().map_or(0.0, |g| g.size().x + 8.0);
        let input = egui::Rect::from_min_max(frame.min + egui::vec2(24.0, 2.0), egui::pos2((frame.max.x - right_pad).max(frame.min.x + 26.0), frame.max.y - 2.0));
        let r = ui.put(
            input,
            egui::TextEdit::singleline(&mut self.filter.text)
                .id(id)
                .frame(egui::Frame::NONE)
                .font(egui::FontId::proportional(lr::UI_SIZE))
                .text_color(lr::TEXT_STRONG())
                .vertical_align(egui::Align::Center)
                .hint_text(egui::RichText::new(crate::tr("Suche")).color(lr::TEXT_DIM()))
                // Tab takes a suggestion instead of moving the focus on
                .lock_focus(!suggestions.is_empty())
                .desired_width(input.width()),
        );
        if !empty && self.sem_view.busy(&self.sem_for) && library::settings::value("semanticSearch").as_bool().unwrap_or(true) {
            crate::semantic_ui::busy_mark(ui, frame, true);
        }
        // The full-text search is running (thin strip at the lower edge)
        if !empty && self.search_job.busy() {
            search_motion::busy_strip(ui.painter(), frame, ui.input(|i| i.time));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
        }
        if let Some(g) = hint {
            let x = frame.right() - 42.0 - g.size().x;
            ui.painter().galley(egui::pos2(x, frame.center().y - g.size().y / 2.0), g, lr::TEXT_DIM());
        }
        if !empty && !narrow {
            let cross = egui::Rect::from_center_size(egui::pos2(help.left() - 11.0, frame.center().y), egui::vec2(18.0, 18.0));
            let resp = ui.interact(cross, id.with("leeren"), egui::Sense::click());
            lr::paint_icon(ui.painter(), egui::Rect::from_center_size(cross.center(), egui::vec2(11.0, 11.0)), lr::Icon::X, if resp.hovered() { lr::TEXT_STRONG() } else { lr::TEXT_DIM() });
            lr::hover_tip(ui, &resp, crate::tr("Suche leeren"));
            if resp.clicked() {
                self.filter.text.clear();
                ui.memory_mut(|m| m.request_focus(id));
            }
        }
        let mut take: Option<Suggestion> = None;
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && self.suggestion > 0 {
            take = suggestions.get(self.suggestion - 1).cloned();
        }
        // Tab: the highlighted suggestion, otherwise the first
        if r.has_focus() && !suggestions.is_empty() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)) {
            take = suggestions.get(self.suggestion.max(1) - 1).cloned();
        }
        if !suggestions.is_empty() {
            let pos = frame.left_bottom() + egui::vec2(0.0, 2.0);
            // wider than the field (it is narrow since 1.7), an overlay, so nothing in the layout moves
            let list_w = field_w.max(320.0);
            egui::Area::new(id.with("vorschlaege")).order(egui::Order::Foreground).fixed_pos(pos).show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).inner_margin(egui::Margin::same(4)).stroke(egui::Stroke::new(1.0, lr::RULE())).show(ui, |ui| {
                    ui.set_width((list_w - 10.0).max(0.0));
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (n, s) in suggestions.iter().enumerate() {
                        if search_suggest::row(ui, s, self.suggestion == n + 1).clicked() {
                            take = Some(s.clone());
                        }
                    }
                });
            });
        }
        if let Some(s) = take {
            let cursor = search_suggest::apply(&mut self.filter.text, &s);
            search_suggest::set_cursor(ui.ctx(), id, cursor);
            self.suggestion = 0;
            // the field keeps the focus (Tab must not move on to the next control)
            ui.memory_mut(|m| {
                m.request_focus(id);
                m.move_focus(egui::FocusDirection::None);
            });
        }
        if self.filter.text.is_empty() && !focus {
            lr::tip_key(ui, &frame_resp, "Suchen, auch nach Feldern wie iso:200", "search");
        }
    }

    /// The metadata columns that filter right now: (title key, values). Also while the columns are being
    /// rebuilt in the background (then from the remembered selection), so the button never flickers.
    pub(super) fn filter_columns(&self) -> Vec<(&'static str, String)> {
        match (&self.facets, &self.facets_job) {
            (Some(f), _) => f.active_columns(),
            (None, Some(job)) => crate::library_filter::remembered_columns(&job.remembered),
            (None, None) => Vec::new(),
        }
    }

    /// The active filters as chips (not the search text, which shows in its field): each flag, the minimum stars,
    /// each label, HDR, each filtering metadata column.
    pub(super) fn filter_chips(&self) -> Vec<FilterChip> {
        let mut out = Vec::new();
        for (bit, name) in [(FLAG_PICKED, "Markiert"), (FLAG_NONE, "Ohne Flagge"), (FLAG_REJECTED, "Abgelehnt")] {
            if self.filter.flags & bit != 0 {
                out.push(FilterChip { text: crate::tr(name).to_string(), value: None, swatch: None, act: ChipAct::Flag(bit) });
            }
        }
        if self.filter.stars_min != 0 {
            out.push(FilterChip { text: format!("★ ≥ {}", self.filter.stars_min), value: None, swatch: None, act: ChipAct::Stars });
        }
        for n in 1..=5u8 {
            if self.filter.labels & (1 << n) != 0 {
                out.push(FilterChip { text: crate::label_names_ui::short(n, 16), value: None, swatch: Some(lr::LABEL(n)), act: ChipAct::Label(n) });
            }
        }
        for (bit, kind) in MERGED_KINDS {
            if self.filter.merged & bit != 0 {
                out.push(FilterChip { text: kind.name().to_string(), value: None, swatch: None, act: ChipAct::Merged(bit) });
            }
        }
        if self.filter.file_type != FILE_ALL {
            let t = [(FILE_RAW, "RAW".to_string()), (FILE_JPEG, "JPEG".to_string()), (FILE_OTHER, crate::tr("Andere").to_string())]
                .into_iter()
                .filter(|(bit, _)| self.filter.file_type & bit != 0)
                .map(|(_, n)| n)
                .collect::<Vec<_>>()
                .join(" + ");
            out.push(FilterChip { text: format!("{}: {t}", crate::tr("Dateityp")), value: Some(t.to_string()), swatch: None, act: ChipAct::FileType });
        }
        for (title, values) in self.filter_columns() {
            out.push(FilterChip { text: format!("{}: {values}", crate::tr(title)), value: Some(values), swatch: None, act: ChipAct::Column(title) });
        }
        out
    }

    /// The active filters for views outside the filter block ([`crate::filter_notice`]): the search, then the chips
    /// (labels as "Etikett", columns with their values). Empty while nothing filters ([`Self::filtering`]); settings
    /// of the view that are no filter (photos/videos, RAW+JPEG stacks) never count.
    pub(crate) fn filter_parts(&self) -> Vec<crate::filter_notice::Part> {
        use crate::filter_notice::Part;
        if !self.filtering() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let text = self.filter.text.trim();
        if !text.is_empty() {
            out.push(Part::new(crate::tr("Suche"), Some(format!("„{text}“"))));
        }
        for c in self.filter_chips() {
            out.push(match c.act {
                ChipAct::Label(_) => Part::new(crate::tr("Etikett"), Some(c.text)),
                ChipAct::Column(title) => Part::new(crate::tr(title), c.value),
                ChipAct::FileType => Part::new(crate::tr("Dateityp"), c.value),
                _ => Part::new(c.text, None),
            });
        }
        out
    }

    fn remove_chip(&mut self, act: &ChipAct) {
        match act {
            ChipAct::Flag(bit) => self.filter.flags &= !bit,
            ChipAct::Stars => self.filter.stars_min = 0,
            ChipAct::Label(n) => self.filter.labels &= !(1 << n),
            ChipAct::Merged(bit) => self.filter.merged &= !bit,
            ChipAct::FileType => self.filter.file_type = FILE_ALL,
            ChipAct::Column(title) => {
                if let Some(f) = &mut self.facets {
                    f.reset_column(title);
                }
                self.refilter = true;
            }
        }
    }

    /// Width of the FILTER button: word, count badge, caret.
    fn filter_button_width(&self, ui: &egui::Ui, n: usize) -> f32 {
        let word = lr::caps(ui.painter(), crate::tr("Filter"), egui::FontId::proportional(lr::UI_SIZE), lr::TEXT_STRONG()).size().x;
        let badge = if n > 0 { 8.0 + ui.painter().layout_no_wrap(n.to_string(), egui::FontId::proportional(10.0), lr::TEXT_STRONG()).size().x.max(8.0) + 8.0 } else { 0.0 };
        10.0 + word + badge + 8.0 + 10.0 + 8.0
    }

    /// Button FILTER (design): opens and closes row 2 with the metadata columns (also ⇧F). The word, the number of
    /// active filters in a round badge, a caret; [`lr::ICON_BTN_ON`] while open, [`lr::WINDOW`] while closed.
    fn filter_button(&mut self, ui: &mut egui::Ui, rect: egui::Rect, chips: &[FilterChip]) {
        let open = self.columns_open;
        let resp = ui.interact(rect, egui::Id::unique("bib-filter-knopf"), egui::Sense::click());
        let p = ui.painter();
        p.rect_filled(rect, lr::RADIUS_INNER, if resp.hovered() { lr::HOVER_FILL() } else if open { lr::ICON_BTN_ON() } else { lr::WINDOW() });
        let word = lr::caps(p, crate::tr("Filter"), egui::FontId::proportional(lr::UI_SIZE), lr::TEXT_STRONG());
        let mut x = rect.left() + 10.0;
        p.galley(egui::pos2(x, rect.center().y - word.size().y / 2.0), word.clone(), lr::TEXT_STRONG());
        x += word.size().x + 8.0;
        if !chips.is_empty() {
            let g = p.layout_no_wrap(chips.len().to_string(), egui::FontId::proportional(10.0), lr::PANEL());
            let badge = egui::Rect::from_min_size(egui::pos2(x, rect.center().y - 8.0), egui::vec2((g.size().x + 8.0).max(16.0), 16.0));
            p.rect_filled(badge, 8.0, lr::TEXT_STRONG());
            p.galley(badge.center() - g.size() / 2.0, g, lr::PANEL());
            x = badge.right() + 8.0;
        }
        lr::paint_icon(p, egui::Rect::from_center_size(egui::pos2(x + 5.0, rect.center().y), egui::vec2(10.0, 10.0)), if open { lr::Icon::CaretUp } else { lr::Icon::CaretDown }, lr::TEXT_DIM());
        let mut tip = lr::with_shortcut("Filter ein-/ausklappen", "filter_row");
        for c in chips {
            tip.push('\n');
            tip.push_str(&c.text);
        }
        lr::hover_tip(ui, &resp, &tip);
        if resp.clicked() {
            self.columns_open = !open;
            self.refilter = true;
        }
    }

    /// The chips of row 1 in `region`: a special source and where the search runs first (both states), then – row 2
    /// closed – the active filters (from four on two and "+N", which opens row 2).
    fn row1_chips(&mut self, ui: &mut egui::Ui, region: egui::Rect, chips: &[FilterChip], id: egui::Id) {
        if region.width() < 30.0 {
            return;
        }
        let clip = ui.painter().with_clip_rect(region.intersect(ui.clip_rect()));
        let font = egui::FontId::proportional(lr::UI_SIZE);
        let mut x = region.left();
        let chip_w = |text: &str, swatch: bool, cross: bool| clip.layout_no_wrap(text.to_string(), font.clone(), lr::TEXT()).size().x + 8.0 + if swatch { 14.0 } else { 0.0 } + if cross { 22.0 } else { 8.0 };
        // a chip; returns the response of its × (or of the whole chip without ×)
        let mut paint = |ui: &mut egui::Ui, x: &mut f32, text: &str, swatch: Option<Color32>, cross: bool, salt: (&str, usize), strong: bool| -> egui::Response {
            let w = chip_w(text, swatch.is_some(), cross);
            let r = egui::Rect::from_min_size(egui::pos2(*x, region.top()), egui::vec2(w, CHIP_H));
            let whole = ui.interact(r.intersect(region), id.with(salt), egui::Sense::click());
            clip.rect_filled(r, lr::RADIUS_INNER, if !cross && whole.hovered() { lr::HOVER_FILL() } else { lr::WINDOW() });
            let mut tx = r.left() + 8.0;
            if let Some(c) = swatch {
                clip.rect_filled(egui::Rect::from_center_size(egui::pos2(tx + 4.0, r.center().y), egui::vec2(8.0, 8.0)), 2.0, c);
                tx += 14.0;
            }
            clip.text(egui::pos2(tx, r.center().y), egui::Align2::LEFT_CENTER, text, font.clone(), if strong { lr::TEXT_STRONG() } else { lr::TEXT() });
            *x = r.right() + CHIP_GAP;
            if !cross {
                return whole;
            }
            let c = egui::Rect::from_center_size(egui::pos2(r.right() - 12.0, r.center().y), egui::vec2(16.0, 16.0));
            let resp = ui.interact(c.intersect(region), id.with((salt.0, salt.1, "x")), egui::Sense::click());
            if resp.hovered() {
                clip.rect_filled(c, 2.0, lr::HOVER_FILL());
            }
            lr::paint_icon(&clip, egui::Rect::from_center_size(c.center(), egui::vec2(9.0, 9.0)), lr::Icon::X, if resp.hovered() { lr::TEXT_STRONG() } else { lr::TEXT_DIM() });
            lr::hover_tip(ui, &resp, crate::tr("Entfernen"));
            resp
        };
        // the special source ("Ähnlich zu …", "Duplikate", "Serien"): × leaves it
        if let Some(text) = self.source_chip() {
            // too long for the row: the chip gives way ("…", full text as tooltip)
            let max_w = (region.right() - x).max(80.0);
            let mut shown = text.clone();
            while chip_w(&shown, false, true) > max_w && shown.chars().count() > 4 {
                let n = shown.chars().count();
                shown = format!("{}…", shown.chars().take(n.saturating_sub(2)).collect::<String>().trim_end());
            }
            let resp = paint(ui, &mut x, &shown, None, true, ("quelle", 0), true);
            lr::truncated_tip(ui, &resp, &text, shown != text, None);
            if resp.clicked() {
                self.leave_special_source();
            }
        }
        // the view "Serien": take over every open series shown with its default choice (asks first, one ⌘Z)
        if self.source == Source::Series {
            let open = self.open_series_shown().len();
            let label = crate::tr("Alle ungesichteten übernehmen …");
            let w = clip.layout_no_wrap(label.to_string(), egui::TextStyle::Button.resolve(ui.style()), lr::TEXT()).size().x + 20.0;
            // a button, not a chip: the usual gap between two buttons (8 pt) after the source chip
            let r = egui::Rect::from_min_size(egui::pos2(x + 8.0 - CHIP_GAP, region.top()), egui::vec2(w, CHIP_H));
            if r.right() <= region.right() {
                let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center)));
                c.set_clip_rect(region.intersect(ui.clip_rect()));
                c.add_enabled_ui(open > 0, |c| {
                    let resp = lr::secondary_button_sized(c, None, label, 0.0, CHIP_H);
                    let tip = if open > 0 {
                        crate::trf!("{n} ungesichtete Serien dieser Ansicht übernehmen: das vorgeschlagene beste Foto wird Titelfoto, die Serie gilt als gesichtet (ein ⌘Z)", n = super::thousands(open))
                    } else {
                        crate::tr("Keine ungesichteten Serien in dieser Ansicht").to_string()
                    };
                    lr::hover_tip(c, &resp, &tip);
                    if resp.clicked() {
                        self.series_accept_request(&mut Vec::new());
                    }
                });
                x = r.right() + CHIP_GAP;
            }
        }
        // searching inside a folder, collection or keyword: where the search runs, a click switches
        if !self.filter.text.trim().is_empty() && matches!(self.source, Source::Folder(..) | Source::Collection(_) | Source::Keyword(_)) {
            let name = self.source_name();
            let shortened = self.search_in_source && name.chars().count() > 18;
            let short: String = if name.chars().count() > 18 { format!("{}…", name.chars().take(17).collect::<String>()) } else { name.clone() };
            let text = if self.search_in_source { crate::menu::i18n::fill_names(crate::tr("Nur in „{a}“"), &[("a", &short)]) } else { crate::tr("Gesamte Bibliothek").to_string() };
            let r = paint(ui, &mut x, &text, None, false, ("wo", 0), false);
            let tip = if self.search_in_source { crate::tr("Sucht nur hier · Klick: in der gesamten Bibliothek suchen") } else { crate::tr("Sucht in der gesamten Bibliothek · Klick: nur hier suchen") };
            lr::truncated_tip(ui, &r, &name, shortened, Some(tip));
            if r.clicked() {
                self.search_in_source = !self.search_in_source;
                self.refilter = true;
            }
        }
        if self.columns_open || chips.is_empty() {
            return;
        }
        let widths: Vec<f32> = chips.iter().map(|c| chip_w(&c.text, c.swatch.is_some(), true)).collect();
        let more_w = chip_w("+99", false, false);
        let shown = chips_shown_of(chips.len(), chips_fitting(&widths, region.right() - x, more_w));
        let mut remove = None;
        for (n, c) in chips.iter().enumerate().take(shown) {
            if paint(ui, &mut x, &c.text, c.swatch, true, ("chip", n), false).clicked() {
                remove = Some(c.act.clone());
            }
        }
        if shown < chips.len() {
            let r = paint(ui, &mut x, &format!("+{}", chips.len() - shown), None, false, ("mehr", 0), true);
            lr::tip_key(ui, &r, "Alle Filter zeigen", "filter_row");
            if r.clicked() {
                self.columns_open = true;
                self.refilter = true;
            }
        }
        if let Some(a) = remove {
            self.remove_chip(&a);
        }
    }

    /// Clears the selection in all metadata columns (also one waiting for its rebuilt columns).
    pub(super) fn reset_metadata_filters(&mut self) {
        if let Some(f) = &mut self.facets {
            f.reset();
        }
        if let Some(job) = &mut self.facets_job {
            job.remembered = Default::default();
        }
        self.refilter = true;
    }

    /// The metadata columns below row 2 over the full width (built in the background).
    fn facets_panel(&mut self, ui: &mut egui::Ui) {
        self.facets_ready();
        if let (None, Some(job)) = (&self.facets, &self.facets_job) {
            // someone is waiting for the lists now
            job.hurry();
        }
        if self.facets.is_none() {
            // being built in the background: the frame stays, nothing jumps when the lists appear
            ui.add_space(4.0);
            let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), crate::library_filter::HEIGHT), egui::Sense::hover());
            ui.painter().rect_filled(r, lr::RADIUS_INNER, lr::GROUP_FILL());
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, crate::tr("Filter werden geladen …"), egui::FontId::proportional(10.5), lr::TEXT_DIM());
        }
        // the column "Ästhetik" names and chooses the scorer it filters by (library_best.rs)
        let (choice, offered) = (self.aesthetic_choice(), self.aesthetic_offered());
        if let Some(f) = &mut self.facets {
            f.aesthetic_choice = Some(choice);
            f.aesthetic_offered = offered;
        }
        if let Some(c) = self.facets.as_mut().and_then(|f| f.take_aesthetic_request()) {
            self.set_aesthetic_choice(c);
        }
        if let Some(f) = &mut self.facets {
            ui.add_space(4.0);
            let t_ui = crate::frame_watch::section("facets: ui");
            let changed = ui.allocate_ui(egui::vec2(ui.available_width(), crate::library_filter::HEIGHT + 26.0), |ui| f.ui(ui)).inner;
            drop(t_ui);
            let request = f.take_keyword_request();
            let own = f.own_columns();
            if changed {
                self.refilter = true;
            }
            self.my_filter_columns_changed(own);
            // Keywords are managed in the keyword column (formerly the left panel)
            if let Some((id, action)) = request {
                self.keyword_action(id, action);
            }
        }
    }

    /// Row 2 over `width`: the quick-filter groups from the left (flags, stars, labels, kind, file type, RAW+JPEG/HDR/focus stacks).
    /// Too narrow for everything on one line: the groups flow onto further lines of the same height
    /// ([`quick_layout`]) – decided by the width alone. The sort order is in row 1.
    pub(super) fn quick_row(&mut self, ui: &mut egui::Ui, width: f32) {
        let top = ui.cursor().min;
        let QuickLayout { groups, my_filters, height } = quick_layout(width);
        for (i, at) in groups.iter().enumerate() {
            let r = egui::Rect::from_min_size(top + at.to_vec2(), egui::vec2(QUICK_GROUPS[i], CTRL_H));
            ui.scope_builder(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| match i {
                0 => self.flag_group(ui),
                1 => self.star_group(ui),
                2 => self.label_group(ui),
                3 => self.kind_group(ui),
                4 => self.file_type_group(ui),
                _ => self.stack_group(ui),
            });
        }
        self.my_filters_button(ui, my_filters.translate(top.to_vec2()));
        ui.allocate_rect(egui::Rect::from_min_size(top, egui::vec2(width, height)), egui::Sense::hover());
    }

    /// "Beste Fotos": its own line (under the quick filters while FILTER is open; scorer names whole at every width;
    /// library_best.rs).
    fn best_line(&mut self, ui: &mut egui::Ui, width: f32) {
        if self.source == Source::Best {
            ui.add_space(4.0);
            let (line, _) = ui.allocate_exact_size(egui::vec2(width, CTRL_H), egui::Sense::hover());
            self.best_controls(ui, line, line.left() - 4.0, CTRL_H);
        }
    }

    /// Sets the sort button width from the fixed order names of the current language (the same in every source and
    /// order, so the button and its arrow never move when the order changes).
    fn measure_sort_button(&self, ui: &egui::Ui) {
        let font = egui::FontId::proportional(lr::UI_SIZE);
        let widths: Vec<f32> = Self::SORT_NAMES.iter().map(|n| lr::caps(ui.painter(), n, font.clone(), lr::TEXT_STRONG()).size().x).collect();
        SORT_BUTTON_NOW.store(sort_button_width(&widths).to_bits(), Ordering::Relaxed);
    }

    /// Sort order with direction in `rect` (row 1, right group): a menu button shaped like the FILTER button (order
    /// name in capitals, caret), then the direction arrow. `compact`: the button shows only its caret, the order is
    /// its tooltip.
    fn sort_controls(&mut self, ui: &mut egui::Ui, rect: egui::Rect, compact: bool) {
        let name = |m: SortOrder| match m {
            SortOrder::CaptureTime => crate::tr("Aufnahme"),
            SortOrder::Name => crate::tr("Dateiname"),
            SortOrder::Stars => crate::tr("Sterne"),
            SortOrder::Aesthetic => crate::tr("Ästhetik"),
            SortOrder::Field(id) => crate::tr(library::meta_fields::def(id).label),
            SortOrder::Own => crate::tr("Eigene Reihenfolge"),
        };
        let button = egui::Rect::from_min_size(rect.min, egui::vec2(if compact { SORT_COMPACT_BUTTON_W } else { sort_button_w() }, CTRL_H));
        let resp = ui.interact(button, egui::Id::new("bib-sort"), egui::Sense::click());
        let popup_id = egui::Popup::default_response_id(&resp);
        if self.take_open_sort_menu() {
            egui::Popup::open_id(ui.ctx(), popup_id);
        }
        let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
        // a viewed folder has no capture times until "Aufnahme" is chosen: until then it is ordered by name, and
        // the button says so
        let shown = self.sort_shown();
        let p = ui.painter();
        p.rect_filled(button, lr::RADIUS_INNER, if resp.hovered() { lr::HOVER_FILL() } else if open { lr::ICON_BTN_ON() } else { lr::WINDOW() });
        let caret = egui::Rect::from_center_size(egui::pos2(button.right() - 10.0 - 5.0, button.center().y), egui::vec2(10.0, 10.0));
        let caret = if compact { egui::Rect::from_center_size(button.center(), caret.size()) } else { caret };
        lr::paint_icon(p, caret, if open { lr::Icon::CaretUp } else { lr::Icon::CaretDown }, lr::TEXT_DIM());
        if compact {
            lr::hover_tip(ui, &resp, &crate::trf!("Sortiert nach: {name}", name = name(shown)));
        } else {
            // the order in capitals like FILTER; a long field name ends in "…" (full name as tooltip)
            let full = name(shown).to_string();
            let room = caret.left() - 6.0 - (button.left() + 10.0);
            let font = egui::FontId::proportional(lr::UI_SIZE);
            let mut text = full.clone();
            let mk = |t: &str| lr::caps(p, t, font.clone(), lr::TEXT_STRONG());
            let mut g = mk(&text);
            while g.size().x > room && text.chars().count() > 2 {
                let n = text.chars().count();
                text = format!("{}…", text.chars().take(n - 2).collect::<String>().trim_end());
                g = mk(&text);
            }
            p.galley(egui::pos2(button.left() + 10.0, button.center().y - g.size().y / 2.0), g, lr::TEXT_STRONG());
            lr::truncated_tip(ui, &resp, &full, text != full, None);
        }
        egui::Popup::menu(&resp).align(egui::RectAlign::BOTTOM_START).show(|ui| {
            ui.set_min_width(sort_button_w());
            for m in self.sort_offered() {
                if ui.selectable_label(m == shown, name(m)).clicked() {
                    self.choose_sort(m);
                }
            }
            if self.sort_field_entries(ui, "filter-bar") {
                ui.close();
            }
            if self.arrange_offered() {
                ui.separator();
                if ui.selectable_label(false, crate::tr("Als Sammlung ordnen …")).clicked() {
                    self.ask_new_collection_from_view();
                    ui.close();
                }
            }
        });
        self.sort_field_picker(ui.ctx(), "filter-bar", button);
        // direction
        let arrow = egui::Rect::from_min_size(egui::pos2(button.right() + SORT_ARROW_GAP, rect.top()), egui::vec2(lr::ICON_BUTTON, CTRL_H));
        let (icon, hint) = self.sort_direction();
        let mut a = ui.new_child(egui::UiBuilder::new().max_rect(arrow).layout(egui::Layout::left_to_right(egui::Align::Center)));
        if lr::icon_button_sized(&mut a, icon, false, &hint, egui::vec2(lr::ICON_BUTTON, CTRL_H), 14.0) && self.source != Source::Best {
            self.sort_reversed = !self.sort_reversed;
            self.refilter = true;
        }
    }

    /// Flags (several can be combined).
    fn flag_group(&mut self, ui: &mut egui::Ui) {
        let f = self.filter.flags;
        let tips = [crate::tr("Markierte zeigen"), crate::tr("Unmarkierte zeigen"), crate::tr("Abgelehnte zeigen")];
        let cells = [
            (lr::Cell::Flag(1), f & FLAG_PICKED != 0, tips[0]),
            (lr::Cell::Flag(0), f & FLAG_NONE != 0, tips[1]),
            (lr::Cell::Flag(-1), f & FLAG_REJECTED != 0, tips[2]),
        ];
        if let Some(i) = lr::seg_cells(ui, "bib-flaggen", &cells, &FLAG_CELLS, CTRL_H) {
            self.filter.flags ^= [FLAG_PICKED, FLAG_NONE, FLAG_REJECTED][i];
        }
    }

    /// At least n stars (five stars; a second click on the same star clears).
    fn star_group(&mut self, ui: &mut egui::Ui) {
        let n = self.filter.stars_min;
        let tips: Vec<String> = (1..=5).map(|k| if k == 1 { crate::tr("Mindestens 1 Stern").to_string() } else { crate::trf!("Mindestens {n} Sterne", n = k) }).collect();
        let cells: Vec<_> = (1..=5u8).map(|k| (lr::Cell::Symbol(lr::Icon::Star, if n >= k { lr::STAR_ON() } else { lr::STAR_OFF() }), false, tips[k as usize - 1].as_str())).collect();
        if let Some(i) = lr::seg_cells(ui, "bib-sterne", &cells, &STAR_CELLS, CTRL_H) {
            let k = i as u8 + 1;
            self.filter.stars_min = if n == k { 0 } else { k };
        }
    }

    /// Color labels (several).
    fn label_group(&mut self, ui: &mut egui::Ui) {
        let names = crate::label_names_ui::tips(false);
        let cells: Vec<_> = (1..=5u8).map(|e| (lr::Cell::Color(lr::LABEL(e)), self.filter.labels & (1 << e) != 0, names[e as usize - 1].as_str())).collect();
        if let Some(i) = crate::label_names_ui::cells(ui, "filter", |ui| lr::seg_cells(ui, "bib-etiketten", &cells, &LABEL_CELLS, CTRL_H)) {
            self.filter.labels ^= 1 << (i + 1);
        }
    }

    /// Photos, videos or both (exactly one).
    fn kind_group(&mut self, ui: &mut egui::Ui) {
        let cells = [
            (lr::Cell::Symbol(lr::Icon::Image, lr::TEXT_DIM()), self.kind == 0, "Nur Fotos"),
            (lr::Cell::Symbol(lr::Icon::Video, lr::TEXT_DIM()), self.kind == 1, "Nur Videos"),
            (lr::Cell::Symbol(lr::Icon::Images, lr::TEXT_DIM()), self.kind == 2, "Fotos und Videos"),
        ];
        if let Some(i) = lr::seg_cells(ui, "bib-art", &cells, &KIND_CELLS, CTRL_H) {
            if i as u8 != self.kind {
                self.kind = i as u8;
                library::settings::set("libraryKind", serde_json::json!(self.kind));
                self.refilter = true;
            }
        }
    }

    /// File type: only RAWs, only JPEGs, only the other image files (HEIC, TIFF, PNG …), or all (exactly one;
    /// Issue #46). The tooltips carry the counts of the source; "JPEG" and "other" also show the camera files of
    /// RAW+JPEG pairs.
    fn file_type_group(&mut self, ui: &mut egui::Ui) {
        let [all, raw, jpeg, other] = self.file_type_counts;
        let tips = [
            crate::trf!("RAW-Dateien ({n})", n = raw),
            crate::trf!("JPEG-Dateien ({n})", n = jpeg),
            crate::trf!("Andere Bilddateien wie HEIC, TIFF, PNG ({n})", n = other),
            crate::trf!("Alle Dateitypen ({n})", n = all),
        ];
        let t = self.filter.file_type;
        let cells = [
            (lr::Cell::Text("RAW", 10.5, lr::TEXT_DIM()), t & FILE_RAW != 0, tips[0].as_str()),
            (lr::Cell::Text("JPEG", 10.5, lr::TEXT_DIM()), t & FILE_JPEG != 0, tips[1].as_str()),
            (lr::Cell::Text(crate::tr("Andere"), 10.5, lr::TEXT_DIM()), t & FILE_OTHER != 0, tips[2].as_str()),
            (lr::Cell::Text(crate::tr("Alle"), 10.5, lr::TEXT_DIM()), t == FILE_ALL, tips[3].as_str()),
        ];
        if let Some(i) = lr::seg_cells(ui, "bib-dateityp", &cells, &FILE_CELLS, CTRL_H) {
            // the types switch on and off one by one (as the labels): RAW + JPEG shows single RAWs, single JPEGs and
            // the pairs; all three on, or "Alle", is no restriction
            self.filter.file_type = match [FILE_RAW, FILE_JPEG, FILE_OTHER].get(i) {
                Some(bit) => match t ^ bit {
                    m if m == FILE_RAW | FILE_JPEG | FILE_OTHER => FILE_ALL,
                    m => m,
                },
                None => FILE_ALL,
            };
            self.refilter = true;
        }
    }

    /// RAW+JPEG as one photo or as two; only merged photos (HDR).
    fn stack_group(&mut self, ui: &mut egui::Ui) {
        let hint = if self.stack { "RAW+JPEG zusammen (ein Foto)" } else { "RAW+JPEG einzeln (zwei Fotos)" };
        let cells = [
            (lr::Cell::Symbol(lr::Icon::Stack, lr::TEXT_DIM()), self.stack, hint),
            (lr::Cell::Text(Kind::Hdr.short(), 10.5, lr::TEXT_DIM()), self.filter.merged & MERGED_HDR != 0, "Nur HDR-Fotos"),
            (lr::Cell::Text(Kind::Focus.short(), 10.5, lr::TEXT_DIM()), self.filter.merged & MERGED_FOCUS != 0, "Nur Fokus-Stapel"),
        ];
        match lr::seg_cells(ui, "bib-raw-jpeg", &cells, &STACK_CELLS, CTRL_H) {
            Some(0) => {
                self.set_together(!self.stack);
            }
            Some(i) => {
                self.filter.merged ^= MERGED_KINDS[i - 1].0;
                self.refilter = true;
            }
            None => {}
        }
    }

    /// Does a filter hide every photo of the source (then [`Self::no_matches`] stands in the empty grid)?
    pub(super) fn no_matches_shown(&self) -> bool {
        self.visible.is_empty() && !self.refilter && !self.first_loading() && self.db.is_some() && (self.filter != Filter::default() || !self.filter_columns().is_empty())
    }

    /// Empty state with an active filter, centred in the empty grid: heading, one dimmed line with what filters,
    /// the way out as buttons of the bar's height (spacing as in the empty library).
    pub(super) fn no_matches(&mut self, ui: &mut egui::Ui) {
        // the same line as in the other modules (filter_notice.rs): how many photos are hidden and by what
        // a saved filter as it was saved goes by its name
        let parts = match self.my_filter_in_force() {
            Some(name) => vec![crate::filter_notice::Part::new(format!("„{name}“"), None)],
            None => self.filter_parts(),
        };
        let reason = crate::filter_notice::hidden_line(self.source_total, &parts);
        // heading, gap, reason, gap, buttons – the block sits a little above the middle of the free area
        let block = 18.0 + 6.0 + 16.0 + 18.0 + lr::BAR_H;
        ui.add_space(((ui.available_height() - block) * 0.42).max(24.0));
        let width = ui.available_width();
        ui.vertical_centered(|ui| {
            // without a search index (being built in the background) the full text finds nothing yet: say so
            let indexing = !self.filter.text.trim().is_empty() && super::INDEX_MISSING.load(Ordering::Relaxed);
            let heading = if indexing { crate::tr("Suchindex wird aufgebaut …") } else { crate::tr("Keine Treffer") };
            ui.label(egui::RichText::new(heading).font(lr::semibold(14.0)).color(lr::TEXT()));
            ui.add_space(6.0);
            let r = ui.add(egui::Label::new(egui::RichText::new(reason).size(lr::UI_SIZE).color(lr::TEXT_DIM())).truncate());
            lr::hover_tip(ui, &r, &crate::filter_notice::full(&self.filter_parts()));
            // a search that cannot have found anything names the cause
            if let Some(p) = self.semantic_problem() {
                ui.add_space(4.0);
                ui.add(egui::Label::new(egui::RichText::new(p).size(lr::UI_SIZE).color(lr::STATE_WARN())).truncate());
                ui.add_space(14.0);
            } else {
                ui.add_space(18.0);
            }
        });
        // buttons centred as one row (their widths from the text, so the row is centred exactly)
        let font = egui::FontId::proportional(lr::UI_SIZE);
        let mut labels = vec![crate::tr(crate::filter_notice::CLEAR)];
        if self.search_in_source {
            labels.push(crate::tr("In der gesamten Bibliothek suchen"));
        }
        // secondary buttons (framed grey, 1.7 correction 3): text plus their padding
        let widths: Vec<f32> = labels.iter().map(|t| ui.painter().layout_no_wrap(t.to_string(), egui::TextStyle::Button.resolve(ui.style()), lr::TEXT()).size().x + 20.0).collect();
        let total = widths.iter().sum::<f32>() + 8.0 * (widths.len() as f32 - 1.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add_space(((width - total) / 2.0).max(0.0));
            for (i, (t, w)) in labels.iter().zip(&widths).enumerate() {
                let _ = (w, &font);
                if lr::secondary_button(ui, None, t).clicked() {
                    if i == 0 {
                        self.reset_all_filters();
                    } else {
                        self.search_in_source = false;
                        self.refilter = true;
                    }
                }
            }
        });
    }

    // ── The filmstrip's filter field and shortcuts (strip_filter.rs) write into this same state ──

    /// Minimum stars of the filter (0 = no restriction).
    pub(crate) fn stars_min(&self) -> u8 {
        self.filter.stars_min
    }

    /// Set the minimum stars (0 = off, at most 5).
    pub(crate) fn set_stars_min(&mut self, n: u8) {
        self.filter.stars_min = n.min(5);
        self.refilter = true;
    }

    /// Label bits of the filter (bit n = label n, 1 red … 5 purple; 0 = no restriction).
    pub(crate) fn label_filter(&self) -> u8 {
        self.filter.labels
    }

    /// Toggle label `l` (1 … 5) in the filter.
    pub(crate) fn toggle_label_filter(&mut self, l: u8) {
        if (1..=5).contains(&l) {
            self.filter.labels ^= 1 << l;
            self.refilter = true;
        }
    }

    /// Does anything filter the view (the gold dot on the filmstrip's funnel)?
    pub(crate) fn any_filter(&self) -> bool {
        self.filtering()
    }

    /// The sort orders offered (display keys for `tr`), in the order of [`Self::sort_index`].
    pub(crate) const SORT_NAMES: [&'static str; 5] = ["Aufnahme", "Dateiname", "Sterne", "Ästhetik", "Eigene Reihenfolge"];

    /// The sort order as shown: a viewed folder is ordered by name until another order is chosen; "Beste Fotos" always
    /// by aesthetic value.
    pub(super) fn sort_shown(&self) -> SortOrder {
        if self.source == Source::Best {
            SortOrder::Aesthetic
        } else if self.viewed_folder().is_some() && !self.view_sort_chosen {
            SortOrder::Name
        } else {
            match self.sort_order {
                // the own sequence only exists in a collection; elsewhere the order is the capture time
                SortOrder::Own if !self.own_order_offered() => SortOrder::CaptureTime,
                // in a collection the capture time is the plain order until "Aufnahme" is chosen there
                SortOrder::CaptureTime if self.own_order_offered() && !self.time_chosen_in_collection => SortOrder::Own,
                o => o,
            }
        }
    }

    /// Does the view offer the own sequence of the photos (a collection or the quick collection)?
    pub(super) fn own_order_offered(&self) -> bool {
        matches!(self.source, Source::Collection(_) | Source::Quick)
    }

    /// The collection whose own sequence the view shows (a collection or the quick collection).
    pub(super) fn own_order_collection(&self) -> Option<i64> {
        match self.source {
            Source::Collection(id) => Some(id),
            Source::Quick => self.quick_id,
            _ => None,
        }
    }

    /// Choose an order of the menus (the filter block's menu, the filmstrip's field).
    pub(super) fn choose_sort(&mut self, m: SortOrder) {
        self.sort_order = m;
        self.view_sort_chosen = true;
        self.time_chosen_in_collection = m == SortOrder::CaptureTime && self.own_order_offered();
    }

    /// The orders the menus offer: "Ästhetik" only where photos can have values (not in a viewed folder, whose photos
    /// are not in the library).
    pub(super) fn sort_offered(&self) -> Vec<SortOrder> {
        let own = self.own_order_offered().then_some(SortOrder::Own);
        own.into_iter().chain(SortOrder::ALL.into_iter().filter(|m| *m != SortOrder::Own && (*m != SortOrder::Aesthetic || !matches!(self.source, Source::Browse(_))))).collect()
    }

    /// Index of the sort order as shown (into [`Self::SORT_NAMES`]).
    pub(crate) fn sort_index(&self) -> usize {
        // a text field: none of the fixed orders (`usize::MAX`)
        SortOrder::ALL.iter().position(|m| *m == self.sort_shown()).unwrap_or(if matches!(self.sort_shown(), SortOrder::Field(_)) { usize::MAX } else { 0 })
    }

    /// Indexes into [`Self::SORT_NAMES`] the menus offer.
    pub(crate) fn sort_indexes_offered(&self) -> Vec<usize> {
        self.sort_offered().iter().filter_map(|m| SortOrder::ALL.iter().position(|x| x == m)).collect()
    }

    /// Choose the sort order by index (the same as the drop-down of the filter block).
    pub(crate) fn set_sort_index(&mut self, i: usize) {
        self.choose_sort(SortOrder::ALL[i.min(SortOrder::ALL.len() - 1)]);
        self.refilter = true;
    }

    /// Ascending sort order?
    pub(crate) fn sort_reversed(&self) -> bool {
        self.sort_reversed
    }

    /// Icon and tooltip of the direction arrow: names what is shown first for the current order (issue #6:
    /// "ascending/descending" was read the wrong way round), plus what a click does.
    pub(crate) fn sort_direction(&self) -> (lr::Icon, String) {
        // "Beste Fotos": always the highest value first (the arrow does nothing there)
        if self.source == Source::Best {
            return (lr::Icon::SortDown, crate::tr("Höchste Ästhetik zuerst").to_string());
        }
        // (shown now, shown after a click, values ascending now?)
        let (now, other, ascending) = match (self.sort_shown(), self.sort_reversed) {
            (SortOrder::Own, r) => (if r { "Eigene Reihenfolge, umgekehrt" } else { "Eigene Reihenfolge" }, "", !r),
            (SortOrder::CaptureTime, false) => ("Neueste zuerst", "Älteste zuerst", false),
            (SortOrder::CaptureTime, true) => ("Älteste zuerst", "Neueste zuerst", true),
            (SortOrder::Name, false) => ("Dateiname A → Z", "Z → A", true),
            (SortOrder::Name, true) => ("Dateiname Z → A", "A → Z", false),
            (SortOrder::Stars, false) => ("Meiste Sterne zuerst", "Wenigste Sterne zuerst", false),
            (SortOrder::Stars, true) => ("Wenigste Sterne zuerst", "Meiste Sterne zuerst", true),
            (SortOrder::Aesthetic, false) => ("Höchste Ästhetik zuerst", "Niedrigste Ästhetik zuerst", false),
            (SortOrder::Aesthetic, true) => ("Niedrigste Ästhetik zuerst", "Höchste Ästhetik zuerst", true),
            (SortOrder::Field(_), false) => ("A → Z, leere zuletzt", "Z → A", true),
            (SortOrder::Field(_), true) => ("Z → A, leere zuletzt", "A → Z", false),
        };
        let hint = if other.is_empty() {
            crate::trf!("{now} · Klick kehrt um", now = crate::tr(now))
        } else {
            crate::trf!("{now} · Klick: {other}", now = crate::tr(now), other = crate::tr(other))
        };
        (if ascending { lr::Icon::SortUp } else { lr::Icon::SortDown }, hint)
    }

    /// Reverse the sort direction (the arrow of the filter block).
    pub(crate) fn toggle_sort_reversed(&mut self) {
        self.sort_reversed = !self.sort_reversed;
        self.refilter = true;
    }

    /// Open the filter block's second row with the metadata columns ("Mehr in der Bibliothek").
    pub(crate) fn open_filter_columns(&mut self) {
        self.columns_open = true;
    }

    /// Is anything filtering the view (search, metadata columns, quick filters)?
    pub(super) fn filtering(&self) -> bool {
        self.filter != Filter::default() || !self.filter_columns().is_empty()
    }

    /// All filters of the view as a smart-collection rule in the app's search syntax: search text, metadata columns,
    /// flags, stars, labels (space = and, `|` = or). `Err`: why the view cannot be saved as a rule (the source on
    /// the left is no rule, or the columns are still being built).
    pub(super) fn smart_rule(&self) -> Result<String, String> {
        let mut parts: Vec<String> = Vec::new();
        match &self.source {
            Source::All => {}
            // a smart collection narrowed further: its own rule and the filters
            Source::Smart(id) => {
                if let Some(r) = self.collections.iter().find(|c| c.id == *id).and_then(|c| c.search.clone()) {
                    parts.push(r);
                }
            }
            // the search runs in the whole library: the folder or collection on the left does not count
            _ if self.search_global() => {}
            _ => return Err(crate::trf!("„{a}“ lässt sich nicht als Regel sichern: wähle links „Alle Fotos“", a = self.source_name())),
        }
        if self.filter.merged != 0 {
            return Err(crate::tr("HDR und Fokus-Stapel lassen sich nicht als Regel sichern").to_string());
        }
        if self.filter.file_type != FILE_ALL {
            return Err(crate::tr("Der Dateityp-Filter lässt sich nicht als Regel sichern").to_string());
        }
        let text = rule_text(&self.filter.text);
        if !text.is_empty() {
            parts.push(text);
        }
        match &self.facets {
            Some(f) => {
                let t = f.as_search()?;
                if !t.is_empty() {
                    parts.push(t);
                }
            }
            None if !self.filter_columns().is_empty() => return Err(crate::tr("Metadaten-Filter werden noch geladen").to_string()),
            None => {}
        }
        parts.extend(quick_rule(self.filter.flags, self.filter.stars_min, self.filter.labels));
        Ok(parts.join(" "))
    }

    /// "Als Smart-Sammlung sichern …": the filters of the view as the conditions of a new smart collection.
    pub(super) fn save_filters_as_smart(&mut self) {
        if let Ok(rule) = self.smart_rule() {
            self.new_smart_rule(None, &rule);
        }
    }

    /// Left part of the bottom bar: the place (strong) and the count (dim), and while something filters the button
    /// "Als Smart-Sammlung sichern …" right behind it (only its symbol when room is short); dimmed with the reason as
    /// tooltip when the view is no rule. The count is cut first when room is short.
    pub(super) fn status_left(&mut self, ui: &mut egui::Ui, place: String, count: String) {
        let font = egui::FontId::proportional(lr::UI_SIZE);
        ui.spacing_mut().item_spacing.x = 0.0;
        // a narrow window leaves no room here: nothing may run under the controls on the right, so the action and a
        // place cut down to its ellipsis are left out
        let action = self.filtering() && ui.available_width() >= 12.0 + ACTION_W;
        let place_w = ui.painter().layout_no_wrap(place.clone(), font.clone(), lr::TEXT_STRONG()).size().x;
        let count_w = ui.painter().layout_no_wrap(count.clone(), font.clone(), lr::TEXT_DIM()).size().x;
        let caption = "Als Smart-Sammlung sichern …";
        let caption_w = ui.painter().layout_no_wrap(crate::tr(caption).to_string(), egui::TextStyle::Button.resolve(ui.style()), lr::TEXT()).size().x + 38.0;
        let captioned = ui.available_width() >= place_w + 12.0 + count_w + 14.0 + caption_w;
        let button_w = if !action { 0.0 } else if captioned { 14.0 + caption_w } else { 14.0 + ACTION_W };
        let room = (ui.available_width() - button_w).max(0.0);
        let place_room = place_w.min(room * 0.6).max(room - 12.0 - count_w).min(place_w);
        if place_room >= MIN_PLACE_W.min(place_w) {
            ui.allocate_ui_with_layout(egui::vec2(place_room + 1.0, ACTION_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(place).font(font.clone()).color(lr::TEXT_STRONG())).truncate());
            });
        }
        let rest = (room - place_room - 12.0).max(0.0);
        if rest > 20.0 {
            ui.add_space(12.0);
            ui.allocate_ui_with_layout(egui::vec2(rest.min(count_w + 1.0), ACTION_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(count).font(font.clone()).color(lr::TEXT_DIM())).truncate());
            });
        }
        if !action {
            return;
        }
        let rule = self.smart_rule();
        ui.add_space(12.0);
        let usable = rule.is_ok();
        let resp = ui.add_enabled_ui(usable, |ui| lr::secondary_button_sized(ui, Some(lr::Icon::Stack), if captioned { caption } else { "" }, ACTION_W, ACTION_H)).inner;
        let tip = match &rule {
            Ok(_) => {
                let mut t = format!("{}\n", crate::tr("Diese Fotos als Smart-Sammlung sichern"));
                t.push_str(crate::tr("Sichert die Filter als Regel: neue passende Fotos kommen von selbst hinzu"));
                if self.kind != 0 {
                    t.push('\n');
                    t.push_str(crate::tr("Fotos/Videos bleibt eine Einstellung der Ansicht, keine Regel"));
                }
                t
            }
            Err(why) => why.clone(),
        };
        lr::hover_tip(ui, &resp, &tip);
        if resp.clicked() && usable {
            self.save_filters_as_smart();
        }
    }

    /// Menu "Zur Auswahl springen": the active photo goes to the middle of the grid.
    pub fn request_jump(&mut self) {
        self.jump_request = true;
    }

    /// Is the active photo outside the visible part of the grid? (Only known once the grid has been drawn.)
    pub(super) fn active_outside_view(&self) -> bool {
        let Some(active) = self.active else { return false };
        if self.grid_cell <= 0.0 || self.grid_view_h <= 0.0 || self.columns == 0 {
            return false;
        }
        let Some(pos) = self.visible.iter().position(|&i| self.rows[i].image == active) else { return false };
        let rows = self.grid_rows_now();
        let Some(top) = rows.top_of_pos(pos) else { return false };
        !crate::grid_jump::in_view(top, self.grid_cell - 2.0, self.grid_y, self.grid_view_h, rows.head_cover())
    }

    /// The actions on the selection at the right end of the status row (call in a right-to-left layout):
    /// turn left, turn right, jump to the selection. Dimmed while nothing is selected; the jump is highlighted
    /// while the active photo is out of view.
    pub(super) fn selection_actions(&mut self, ui: &mut egui::Ui) {
        let usable = !self.nothing_selected && self.active.is_some();
        // right to left: the jump first, so it ends up at the far right; plain icon buttons (design)
        let outside = usable && self.active_outside_view();
        let size = egui::vec2(ACTION_W, ACTION_H);
        let tip = lr::with_shortcut("Zur Auswahl springen", "jump_to_selection");
        let jump = ui.add_enabled_ui(usable, |ui| {
            if !outside {
                ui.multiply_opacity(lr::DIM_OPACITY());
            }
            lr::icon_button_sized(ui, lr::Icon::Crosshair, outside, &tip, size, 15.0)
        }).inner;
        if jump && usable {
            self.jump_request = true;
        }
        ui.add_space(4.0);
        let (t_l, t_r) = (lr::with_shortcut("Nach links drehen", "rotate_left"), lr::with_shortcut("Nach rechts drehen", "rotate_right"));
        let turn = ui.add_enabled_ui(usable, |ui| {
            if !usable {
                ui.multiply_opacity(lr::DIM_OPACITY());
            }
            // right to left: right turn first
            let r = lr::icon_button_sized(ui, lr::Icon::RotCw, false, &t_r, size, 15.0);
            let l = lr::icon_button_sized(ui, lr::Icon::RotCcw, false, &t_l, size, 15.0);
            if r { Some(true) } else if l { Some(false) } else { None }
        }).inner;
        if let Some(cw) = turn.filter(|_| usable) {
            self.turn_request = Some(cw);
        }
    }

    /// The button "expand / collapse all series" of the status row (left of turn and jump).
    pub(super) fn series_all_cell(&mut self, ui: &mut egui::Ui) {
        if super::series_all_button(ui, self.series_all(), ACTION_W, ACTION_H) {
            self.series_all_click();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A half-typed "or" or an open quotation mark must not change the neighbouring parts of the rule.
    #[test]
    fn rule_text_is_self_contained() {
        assert_eq!(rule_text("foo |"), "foo");
        assert_eq!(rule_text("| foo"), "foo");
        assert_eq!(rule_text("  OR foo ODER "), "foo");
        assert_eq!(rule_text("a | b"), "a | b");
        assert_eq!(rule_text("\"x OR\""), "\"x OR\"");
        assert_eq!(rule_text("\"abc"), "\"abc\"");
        let joined = format!("{} rating:>=3", rule_text("foo |"));
        let q = library::search::parse(&joined);
        assert_eq!(q.clauses.len(), 2, "the rule must stay an AND: {q:?}");
    }

    #[test]
    fn row2_flows_without_overlap() {
        for width in (200..=1600).step_by(10) {
            let w = width as f32;
            let QuickLayout { groups, my_filters, height } = quick_layout(w);
            let rects: Vec<egui::Rect> = groups.iter().zip(QUICK_GROUPS).map(|(p, gw)| egui::Rect::from_min_size(*p, egui::vec2(gw, CTRL_H))).collect();
            for (i, a) in rects.iter().enumerate() {
                // (narrower than flags and button side by side: the button stands behind the flags)
                assert!(i > 0 && a.width() > w - 40.0 || !a.shrink(0.1).intersects(my_filters.shrink(0.1)), "button over a group at {w}: {a:?}");
                assert!(a.right() <= w.max(QUICK_GROUPS[i]) + 0.1 && a.bottom() <= height + 0.1, "outside at {w}: {a:?}");
                for b in &rects[i + 1..] {
                    assert!(!a.shrink(0.1).intersects(b.shrink(0.1)), "overlap at {w}: {a:?} {b:?}");
                }
            }
        }
        // wide: one line of the design height; the narrow centre of a small window: the groups wrap
        assert_eq!(quick_layout(900.0).height, lr::FILTER_ROW2_H);
        assert!(quick_layout(400.0).height >= 2.0 * lr::FILTER_ROW2_H);
    }

    /// The sort button is at least as wide as the widest fixed order name plus margins, within its bounds, and the
    /// same for every order (it is computed from the list of names, not from the order shown).
    #[test]
    fn sort_button_fits_the_widest_name() {
        assert_eq!(sort_button_width(&[]), SORT_BUTTON_MIN_W);
        assert_eq!(sort_button_width(&[60.0, 70.0]), SORT_BUTTON_MIN_W);
        assert_eq!(sort_button_width(&[140.0, 80.0]), 140.0 + 36.0);
        assert_eq!(sort_button_width(&[400.0]), SORT_BUTTON_MAX_W);
    }

    /// Row 1 gives way in order: search field, view switch to symbols, ✦ ▷, full sort order, search field to its
    /// magnifier; the sort order never goes, and nothing runs past the width.
    #[test]
    fn row1_gives_way_in_order() {
        let (left, text, icons) = (8.0 + 90.0 + 8.0, 160.0, 64.0);
        let wide = row1_plan(1200.0, left, text, icons);
        assert_eq!(wide, Row1Plan { search_w: SEARCH_W, tools: true, sort_w: sort_w(), view_icons: false, view_w: text });
        let rank = |p: &Row1Plan| p.view_icons as u8 + !p.tools as u8 + (p.sort_w < sort_w()) as u8;
        let mut last = wide;
        for width in (200..=1200).rev() {
            let p = row1_plan(width as f32, left, text, icons);
            assert!(rank(&p) >= rank(&last), "order at {width}: {last:?} -> {p:?}");
            if rank(&p) > rank(&last) {
                assert!(last.search_w < SEARCH_MIN + 1.0, "gave way early at {width}: {last:?}");
            }
            assert!(!p.tools || !(p.sort_w < sort_w()) && (p.view_icons || p.tools));
            if !p.tools {
                assert!(p.view_icons, "tools before the switch at {width}");
            }
            if p.sort_w < sort_w() {
                assert!(!p.tools);
            }
            let used = p.search_w + left + p.sort_w + RIGHT_GAP + p.view_w + if p.tools { TOOLS_W } else { 0.0 };
            if p.search_w > CTRL_H {
                assert!(used <= width as f32 + 0.1, "overflow at {width}: {p:?}");
            }
            last = p;
        }
        assert_eq!((last.sort_w, last.search_w, last.view_icons), (SORT_COMPACT_W, CTRL_H, true));
    }

    /// Design: up to three filters as chips, from four on two chips and "+N"; never more than fit.
    #[test]
    fn chips_two_and_plus_n_from_four() {
        assert_eq!(chips_shown_of(3, 9), 3);
        assert_eq!(chips_shown_of(4, 9), 2);
        assert_eq!(chips_shown_of(7, 9), 2);
        assert_eq!(chips_shown_of(3, 1), 1);
        assert_eq!(chips_shown_of(0, 9), 0);
    }

    /// HDR and focus stacks filter apart; both chosen show either kind. They combine with the other attributes.
    #[test]
    fn merged_filters_tell_the_kinds_apart() {
        let row = |name: &str, merged: bool| Row { name: name.into(), status: if merged { library::merge::STATUS_VIRTUAL as u8 } else { 0 }, ..Row::default() };
        let kinds = ["DP2M0001-HDR.dng", "DP2M0001-Focus.dng"].map(|n| merged_bit(&row(n, true)));
        assert_eq!(kinds, [MERGED_HDR, MERGED_FOCUS]);
        assert_eq!(merged_bit(&row("DP2M0001.X3F", false)), 0);
        let shows = |f: &Filter| [0, MERGED_HDR, MERGED_FOCUS].map(|m| f.attributes_match(0, 0, 0, m));
        let mut f = Filter::default();
        assert_eq!((f.attributes_active(), shows(&f)), (false, [true, true, true]));
        f.merged = MERGED_HDR;
        assert_eq!((f.attributes_active(), shows(&f)), (true, [false, true, false]));
        f.merged = MERGED_FOCUS;
        assert_eq!(shows(&f), [false, false, true]);
        f.merged = MERGED_ALL;
        assert_eq!(shows(&f), [false, true, true]);
        f.stars_min = 3;
        assert_eq!(shows(&f), [false, false, false], "the other attributes still count");
        f.clear_attributes();
        assert!(f.merged == 0 && !f.attributes_active());
    }

    /// File type filter (Issue #46): RAW, JPEG, other image files, all; videos only with "all"; it counts as a filter.
    /// The formats come from the real extension table (jpg/jpeg/JPG are one format).
    #[test]
    fn file_type_filter() {
        let fmt = |name: &str| library::format_from_extension(name).unwrap_or("WEBP");
        let table = [
            ("a.jpg", FILE_JPEG),
            ("a.jpeg", FILE_JPEG),
            ("A.JPG", FILE_JPEG),
            ("a.jpe", FILE_JPEG),
            ("a.heic", FILE_OTHER),
            ("a.HIF", FILE_OTHER),
            ("a.tiff", FILE_OTHER),
            ("a.tif", FILE_OTHER),
            ("a.png", FILE_OTHER),
            ("a.webp", FILE_OTHER),
            ("a.X3F", FILE_RAW),
            ("a.CR3", FILE_RAW),
            ("a.dng", FILE_RAW),
            ("a.NEF", FILE_RAW),
        ];
        for (name, class) in table {
            let f = fmt(name);
            assert_eq!(file_type_class(f), Some(class), "{name} ({f})");
            for t in [FILE_ALL, FILE_RAW, FILE_JPEG, FILE_OTHER, FILE_RAW | FILE_JPEG, FILE_JPEG | FILE_OTHER] {
                assert_eq!(file_type_matches(t, f), t == FILE_ALL || t & class != 0, "{name} type {t}");
            }
        }
        assert_eq!(file_type_class("JPEG"), Some(FILE_JPEG));
        assert_eq!(file_type_class("JXL"), Some(FILE_OTHER));
        assert_eq!(file_type_class("VIDEO"), None);
        for t in [FILE_RAW, FILE_JPEG, FILE_OTHER] {
            assert!(!file_type_matches(t, "VIDEO"));
        }
        assert!(file_type_matches(FILE_ALL, "VIDEO"));
        // RAW+JPEG pair shown as one photo: the RAW stands for it, its camera JPEG only shows under "JPEG"
        for (t, raw, half) in [(FILE_ALL, true, false), (FILE_RAW, true, false), (FILE_JPEG, false, true), (FILE_OTHER, false, false), (FILE_RAW | FILE_JPEG, true, false), (FILE_JPEG | FILE_OTHER, false, true)] {
            assert_eq!([file_type_shows(t, "CR3", false), file_type_shows(t, "JPG", true)], [raw, half], "pair, type {t}");
        }
        // pairs shown as two photos: the JPEG half is a JPEG like any other
        assert!(file_type_shows(FILE_ALL, "JPG", false) && file_type_shows(FILE_JPEG, "JPG", false));
        assert_eq!([file_type_parse("raw"), file_type_parse("raw+jpeg"), file_type_parse("jpeg,other"), file_type_parse("all")], [FILE_RAW, FILE_RAW | FILE_JPEG, FILE_JPEG | FILE_OTHER, FILE_ALL]);
        let mut f = Filter::default();
        f.file_type = FILE_RAW | FILE_JPEG;
        assert!(f.attributes_active());
        f.clear_attributes();
        assert_eq!(f.file_type, FILE_ALL);
    }

    /// The quick filters become rule terms the search understands, with the same meaning.
    #[test]
    fn quick_filters_as_rule() {
        assert!(quick_rule(0, 0, 0).is_empty());
        let r = quick_rule(FLAG_PICKED | FLAG_NONE, 3, (1 << 1) | (1 << 4));
        assert_eq!(r, vec!["flag:picked | flag:none".to_string(), "rating:>=3".into(), "label:red | label:blue".into()]);
        assert_eq!(library::search::flag_value("picked"), Some(1));
        assert_eq!(library::search::flag_value("none"), Some(0));
        assert_eq!(library::search::flag_value("rejected"), Some(-1));
        for (i, n) in ["red", "yellow", "green", "blue", "purple"].iter().enumerate() {
            assert_eq!(library::search::label_value(n), Some(i as u8 + 1));
        }
        let q = format!("{:?}", library::search::parse("rating:>=3"));
        assert!(q.contains("rating") && q.contains(">="), "{q}");
    }

    #[test]
    fn column_chips_overflow_into_plus_n() {
        // all fit
        assert_eq!(chips_fitting(&[60.0, 40.0], 200.0, 36.0), 2);
        // the last one needs no room for "+N"
        assert_eq!(chips_fitting(&[60.0, 40.0], 105.0, 36.0), 2);
        // second does not fit with the reserve for "+N" → one chip, "+2"
        assert_eq!(chips_fitting(&[60.0, 40.0, 40.0], 120.0, 36.0), 1);
        // not even the first: only "+N"
        assert_eq!(chips_fitting(&[60.0, 40.0], 50.0, 36.0), 0);
        assert_eq!(chips_fitting(&[], 50.0, 36.0), 0);
    }

    /// The real clicks of the sort menus: open the drop-down, click "Weiteres Feld …" (press in one frame, release in
    /// the next, as the window delivers them) – the chooser of the catalogue fields must open and stay open. Until
    /// 1.9.1 the release of that click counted as a click outside the new chooser and closed it in its first frame.
    #[test]
    fn more_field_entry_opens_the_chooser() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let ctx = egui::Context::default();
        lr::apply_theme(&ctx);
        let mut library = LibraryView::new(&ctx);
        // the view restores the sort order saved in the shared settings; other tests change it – start from the default
        library.sort_order = crate::library_ui::SortOrder::CaptureTime;
        // a restored viewed folder (state of other tests) would show "Dateiname" until an order was chosen
        library.view_sort_chosen = true;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0));
        // one frame with these events; returns the texts drawn and where
        let mut frame = |library: &mut LibraryView, events: Vec<egui::Event>, strip: bool| -> Vec<(String, egui::Rect)> {
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let out = crate::ui_test::run(&ctx, input, |ui| {
                ui.scope_builder(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(egui::pos2(300.0, 20.0), egui::vec2(600.0, CTRL_H))), |ui| {
                    if strip {
                        library.strip_sort_fields(ui, CTRL_H);
                    } else {
                        library.sort_controls(ui, egui::Rect::from_min_size(egui::pos2(300.0, 20.0), egui::vec2(sort_w(), CTRL_H)), false);
                    }
                });
            });
            out.shapes.iter().filter_map(|s| match &s.shape { egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect())), _ => None }).collect()
        };
        let press = |p: egui::Pos2, down: bool| vec![egui::Event::PointerMoved(p), egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: down, modifiers: egui::Modifiers::NONE }];
        let find = |texts: &[(String, egui::Rect)], what: &str| texts.iter().find(|(t, _)| t == what).map(|(_, r)| r.center());
        let more = crate::tr("Weiteres Feld …").to_string();
        let search = crate::tr("Feld suchen …").to_string();
        for (strip, button) in [(false, crate::tr("Aufnahme").to_uppercase()), (true, crate::tr("Textfeld …").to_string())] {
            let texts = frame(&mut library, vec![], strip);
            let at = find(&texts, &button).unwrap_or_else(|| panic!("drop-down {button:?} not drawn: {texts:?}"));
            frame(&mut library, press(at, true), strip);
            let texts = frame(&mut library, press(at, false), strip);
            let texts = if find(&texts, &more).is_some() { texts } else { frame(&mut library, vec![], strip) };
            let entry = find(&texts, &more).unwrap_or_else(|| panic!("menu without {more:?} (strip {strip}): {texts:?}"));
            frame(&mut library, press(entry, true), strip);
            frame(&mut library, press(entry, false), strip);
            for n in 0..3 {
                let texts = frame(&mut library, vec![], strip);
                assert!(find(&texts, &search).is_some(), "chooser closed again in frame {n} after the click (strip {strip}): {texts:?}");
                assert!(find(&texts, &more).is_none(), "the menu closes when the chooser opens (strip {strip})");
            }
            // a press outside closes it
            let outside = egui::pos2(1100.0, 850.0);
            frame(&mut library, press(outside, true), strip);
            frame(&mut library, press(outside, false), strip);
            let texts = frame(&mut library, vec![], strip);
            assert!(find(&texts, &search).is_none(), "a click outside closes the chooser (strip {strip})");
        }
    }

    /// Row 2 keeps its five quick-filter groups and the sort direction inside the width, never overlapping,
    /// from narrow to wide windows.
    #[test]
    fn quick_row_groups_do_not_overlap() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let ctx = egui::Context::default();
        lr::apply_theme(&ctx);
        let mut library = LibraryView::new(&ctx);
        for width in (360..=1600).step_by(20) {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1800.0, 600.0))), ..Default::default() };
            let output = crate::ui_test::run(&ctx, input, |ui| {
                ui.allocate_ui(egui::vec2(width as f32, 400.0), |ui| {
                    ui.set_width(width as f32);
                    library.quick_row(ui, width as f32);
                });
            });
            let groups: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if rect.fill == lr::PANEL_DARK() && rect.rect.height() >= CTRL_H - 0.5 && rect.rect.width() >= 29.0 => Some(rect.rect),
                    _ => None,
                })
                .collect();
            // flags, stars, labels, kind, file type, RAW+JPEG/HDR/focus stacks (the dropdown may add its own frame)
            assert!(groups.len() >= 6, "missing groups at width {width}: {groups:?}");
            for (i, first) in groups.iter().enumerate() {
                assert!(first.right() <= width as f32 + 0.1, "outside at width {width}: {first:?}");
                for second in &groups[i + 1..] {
                    assert!(!first.shrink(0.1).intersects(second.shrink(0.1)), "overlap at width {width}: {first:?} {second:?}");
                }
            }
        }
    }
}
