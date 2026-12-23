//! The info bar in the photo (1.7): a floating field at the top left of the photo, [`lr::GAP`] from its edges, on
//! [`lr::PANEL_FLOAT`], text 10.5/17 in [`lr::TEXT`] / [`lr::TEXT_STRONG`], as wide as its content. The key I steps
//! through its levels: 1 row (exposure) → 2 rows (file name and camera / exposure) → 4 rows (+ lens · date / size ·
//! format) → off. The arrow at its right opens all 4 rows and, closed again, goes back to the level before.
//!
//! It replaces the former info box at the top right of the image area and keeps what that box said: a merged photo's
//! virtual note, HDR headroom, the conditions of the photo (a yellow mark, the text stays in TEXT), and the label of a
//! single exposure held down in the merge tool (thin gold frame).
//!
//! Floating fields (stage 3) never lie above it: they are handed in as [`App::info_bar_avoid`] and the bar moves
//! right of them (or below, when no room is left beside them), see [`place`].

use eframe::egui;

use crate::menu::i18n::DeComma as _;
use crate::{lr, App};

/// Font size and line height of the bar (design: 10.5 / 17).
const FONT: f32 = 10.5;
const LINE_H: f32 = 17.0;
/// Padding: left, right (before the arrow), top, bottom; gap between the two parts of a row and before the arrow.
const PAD_L: f32 = 10.0;
const PAD_R: f32 = 4.0;
const PAD_T: f32 = 5.0;
const PAD_B: f32 = 6.0;
const PART_GAP: f32 = 10.0;
/// The arrow button at the right end.
const ARROW: f32 = 22.0;

/// Number of rows of the main block at an info level (1, 2 or 4; 0 = off).
pub fn rows_at(level: u8) -> usize {
    match level {
        0 => 0,
        1 => 1,
        2 => 2,
        _ => 4,
    }
}

/// Next level of the key I: 1 → 2 → 3 (4 rows) → off → 1.
pub fn next_level(level: u8) -> u8 {
    (level + 1) % 4
}

/// Level after a click on the arrow: open = all rows, remembering the level before (`before`); closed again = back to
/// that level (1 when there was none).
pub fn arrow_level(level: u8, before: &mut u8) -> u8 {
    if level >= 3 {
        if (1..3).contains(before) { *before } else { 1 }
    } else {
        *before = level;
        3
    }
}

/// Place of a bar of `size` at the top left of `photo` ([`lr::GAP`] in), inside `clip`, never under one of the
/// floating fields in `avoid`: it moves right of a field it would touch, and below it when no room is left there.
pub fn place(photo: egui::Rect, clip: egui::Rect, size: egui::Vec2, avoid: &[egui::Rect]) -> egui::Rect {
    let area = photo.intersect(clip).shrink(lr::GAP);
    let mut rect = egui::Rect::from_min_size(area.min, size);
    // a few rounds are enough for fields side by side or stacked
    for _ in 0..8 {
        let Some(hit) = avoid.iter().find(|f| f.expand(lr::GAP / 2.0).intersects(rect)) else { break };
        let right = egui::Rect::from_min_size(egui::pos2(hit.right() + lr::GAP, rect.top()), size);
        rect = if right.right() <= area.right() { right } else { egui::Rect::from_min_size(egui::pos2(area.left(), hit.bottom() + lr::GAP), size) };
    }
    rect
}

/// One row of the bar: the first part (the file name in [`lr::TEXT_STRONG`]) and a second one after a gap.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub a: String,
    pub b: String,
    pub strong: bool,
    /// a condition of the photo: a yellow mark before the text
    pub notice: bool,
}

impl Row {
    fn new(a: impl Into<String>, b: impl Into<String>) -> Self {
        Self { a: a.into(), b: b.into(), strong: false, notice: false }
    }
}

/// The rows of a level from the photo's values (pure, for the tests): `level` 1 = exposure, 2 = name + camera /
/// exposure, 3 = also lens · date and size · format.
pub fn rows(level: u8, name: &str, camera: Option<&str>, exposure: Option<&str>, lens: Option<&str>, date: Option<&str>, size: Option<&str>, format: Option<&str>) -> Vec<Row> {
    let mut v = Vec::new();
    if level == 0 {
        return v;
    }
    // an empty `name`: the filmstrip header already shows it, the camera then starts the row
    if level >= 2 {
        match (name.is_empty(), camera) {
            (false, c) => v.push(Row { strong: true, ..Row::new(name, c.unwrap_or_default()) }),
            (true, Some(c)) => v.push(Row::new(c, "")),
            (true, None) => {}
        }
    }
    // the exposure row stays even when the value is missing (a still loading photo: its name at level 1)
    match exposure {
        Some(e) => v.push(Row::new(e, "")),
        None if level == 1 && !name.is_empty() => v.push(Row { strong: true, ..Row::new(name, "") }),
        None => {}
    }
    if level >= 3 {
        let pair = |x: Option<&str>, y: Option<&str>| match (x, y) {
            (Some(x), y) => Some(Row::new(x, y.unwrap_or_default())),
            (None, Some(y)) => Some(Row::new(y, "")),
            (None, None) => None,
        };
        v.extend(pair(lens, date));
        v.extend(pair(size, format));
    }
    v
}

/// Laid-out bar: the galleys of each row (first and second part), the place, the arrow's rectangle.
struct Layout {
    rows: Vec<(std::sync::Arc<egui::Galley>, Option<std::sync::Arc<egui::Galley>>, bool)>,
    peek: bool,
    rect: egui::Rect,
}

/// Where the filmstrip stands this frame (the panel layout in `main.rs` and the info bar read the same state).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StripVisibility {
    /// no filmstrip in this view at all (the grid without a comparison)
    pub no_strip: bool,
    /// the strip itself is shown (pinned or peeking)
    pub shown: bool,
    /// collapsed, its header alone stays as a slim bar
    pub bar: bool,
}

impl StripVisibility {
    /// Its header row ("Ordner · 1 Foto / NAME") is on screen, open or collapsed.
    pub(crate) fn header(&self) -> bool {
        self.shown || self.bar
    }
}

impl App {
    /// The filmstrip's visibility: not in the grid (except a comparison), not in the darkroom's "image only", only the
    /// strip itself in the fullscreen preview (F), never in Print and the slideshow (they draw their own).
    pub(crate) fn strip_visibility(&self) -> StripVisibility {
        let no_strip = self.in_grid() && !self.lib.compare_open();
        let image_only = self.darkroom_active() && self.darkroom.image_only;
        let other = self.print_room.open || self.slideshow.takes_window();
        let full = self.full_preview_on();
        StripVisibility {
            no_strip,
            shown: !no_strip && !other && (self.show_filmstrip || self.peek[1]) && !image_only,
            bar: !no_strip && !other && !full && !image_only,
        }
    }

    /// The info bar's rows for the active photo at the current level (none when it is off or nothing is shown).
    fn info_bar_rows(&self, ctx: &egui::Context) -> Option<(Vec<Row>, Option<String>)> {
        if self.info_level == 0 {
            return None;
        }
        let i = self.active_entry()?;
        let e = self.entries.get(i)?;
        let c = self.current.as_ref().filter(|c| c.index == i);
        let field = |k: &str| c.and_then(|c| c.loaded.info.iter().find(|(n, _)| n == k).map(|(_, v)| crate::show_text(v).trim().to_string())).filter(|v| !v.is_empty() && v != "–");
        // photo still loading: the exposure from the library, so the bar does not appear only later
        let exposure = match c {
            // the summary of other cameras comes from rawdev with a decimal point ("f/7.1", "1.3 s")
            Some(c) if !c.loaded.summary.is_empty() => Some(c.loaded.summary.de_comma()),
            Some(_) => None,
            None => self.lib.exposure_line(e.image),
        };
        // the camera's exposure compensation appended when it is not 0 (issue #13)
        let comp = field("Korrektur").and_then(|v| crate::exposure_comp::from_details(&v)).or_else(|| self.lib.exposure_comp.get(&e.path, Some(ctx)));
        let exposure = with_compensation(exposure, comp);
        let size = c.filter(|c| c.loaded.full_size[0] > 0 && c.loaded.full_size[1] > 0).map(|c| {
            let mut s = crate::binning_ui::info_size(&c.loaded);
            if let Some(headroom) = c.loaded.facts.as_ref().and_then(|d| d.hdr_headroom) {
                let on = self.display.hdr_on && self.display.hdr_possible != Some(false);
                s.push_str(&format!(" · HDR {:.1}×{}", headroom, if on { String::new() } else { format!(" ({})", crate::tr("aus")) }).de_comma());
            }
            s
        });
        let format = format_of(&e.path);
        let (camera, lens, date) = (field("Kamera"), field("Objektiv"), field("Aufnahme"));
        // the file name only when the filmstrip header does not already show it
        let name = if self.strip_visibility().header() { "" } else { e.name.as_str() };
        let mut v = rows(self.info_level, name, camera.as_deref(), exposure.as_deref(), lens.as_deref(), date.as_deref(), size.as_deref(), format.as_deref());
        if let Some(note) = crate::library_ui::virtual_note(e.file, e.state as i64) {
            v.push(Row::new(note, ""));
        }
        // the camera JPEG of a RAW+JPEG pair is open (its edits are the JPEG's own): said first
        if self.lib.is_pair_jpeg(e.image) {
            v.insert(0, Row { strong: true, ..Row::new(crate::tr("Kamera-JPEG").to_string(), "") });
        }
        // conditions of this photo (damaged, Sigma-exact unavailable, look missing …): at every level
        for n in self.photo_notices(i) {
            v.push(Row { notice: true, ..Row::new(n.short, "") });
        }
        // a single exposure of a merged photo is shown (held down in the tool): said first, thin gold frame
        let peek = self.merge_info().and_then(|mi| crate::hdr_paint::peek_label(ctx, &mi));
        // nothing known yet and the name stands in the filmstrip header: no empty bar
        if v.is_empty() && peek.is_none() {
            return None;
        }
        Some((v, peek))
    }

    fn info_bar_layout(&self, ctx: &egui::Context, photo: egui::Rect, clip: egui::Rect) -> Option<Layout> {
        // a dialog above everything: the photo info must not shine through it
        if self.darkroom.card_open().is_some() || ctx.memory(|m| m.top_modal_layer().is_some()) || self.darkroom_covers_image() {
            return None;
        }
        let (rows, peek) = self.info_bar_rows(ctx)?;
        let area = photo.intersect(clip).shrink(lr::GAP);
        let max_text = (area.width() - PAD_L - PAD_R - PART_GAP - ARROW).max(40.0);
        let font = egui::FontId::proportional(FONT);
        let job = |text: &str, color: egui::Color32, max: f32| {
            let mut j = egui::text::LayoutJob::simple_singleline(text.to_string(), font.clone(), color);
            j.wrap = egui::text::TextWrapping { max_width: max.max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
            ctx.fonts_mut(|f| f.layout_job(j))
        };
        let mut laid = Vec::new();
        if let Some(p) = &peek {
            laid.push((job(p, lr::TEXT_STRONG(), max_text), None, false));
        }
        for r in &rows {
            let mark = if r.notice { 12.0 } else { 0.0 };
            let a = job(&r.a, if r.strong { lr::TEXT_STRONG() } else { lr::TEXT() }, max_text - mark);
            let rest = max_text - mark - a.size().x - PART_GAP;
            let b = (!r.b.is_empty() && rest > 24.0).then(|| job(&r.b, lr::TEXT(), rest));
            laid.push((a, b, r.notice));
        }
        let text_w = laid.iter().map(|(a, b, n)| a.size().x + b.as_ref().map_or(0.0, |b| PART_GAP + b.size().x) + if *n { 12.0 } else { 0.0 }).fold(0.0, f32::max);
        let size = egui::vec2(PAD_L + text_w + PART_GAP + ARROW + PAD_R, PAD_T + LINE_H * laid.len() as f32 + PAD_B);
        let rect = place(photo, clip, size, &self.info_bar_avoid);
        Some(Layout { rows: laid, peek: peek.is_some(), rect })
    }

    /// Where the info bar lies, `None` when it is not shown: the film strip of the darkroom leaves this place free (no
    /// perforation or edge print under the text).
    pub(crate) fn info_zone(&self, ctx: &egui::Context, photo: egui::Rect, clip: egui::Rect) -> Option<egui::Rect> {
        self.info_bar_layout(ctx, photo, clip).map(|l| l.rect)
    }

    /// Draw the info bar over `photo` (clipped to `clip`, the image area); the arrow at its right opens all rows.
    /// Not while the lights are dimmed (only the photo then) or a dialog is open.
    pub(crate) fn info_bar(&mut self, ctx: &egui::Context, photo: egui::Rect, clip: egui::Rect) {
        if self.lights > 0 {
            return;
        }
        let Some(l) = self.info_bar_layout(ctx, photo, clip) else { return };
        let level = self.info_level;
        let open = level >= 3;
        let tip = if open { lr::with_shortcut("Weniger Aufnahmedaten", "info_overlay") } else { lr::with_shortcut("Alle Aufnahmedaten", "info_overlay") };
        let area = egui::Area::new(egui::Id::unique("info-bar")).order(egui::Order::Foreground).fixed_pos(l.rect.min).constrain(false).show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(l.rect.size(), egui::Sense::hover());
            let p = ui.painter();
            // a floating surface over the blurred photo (float_backdrop.rs)
            crate::float_backdrop::paint(p, rect, lr::RADIUS_SURFACE);
            if l.peek {
                p.rect_stroke(rect, lr::RADIUS_SURFACE, egui::Stroke::new(1.0, lr::GOLD()), egui::StrokeKind::Inside);
            }
            let mut y = rect.top() + PAD_T;
            for (a, b, notice) in l.rows {
                let mut x = rect.left() + PAD_L;
                if notice {
                    let c = egui::pos2(x + 4.0, y + LINE_H / 2.0);
                    p.add(egui::Shape::convex_polygon(vec![c + egui::vec2(0.0, -4.0), c + egui::vec2(4.5, 3.5), c + egui::vec2(-4.5, 3.5)], crate::photo_state::YELLOW, egui::Stroke::NONE));
                    x += 12.0;
                }
                let ay = y + (LINE_H - a.size().y) / 2.0;
                let aw = a.size().x;
                p.galley(egui::pos2(x, ay), a, lr::TEXT());
                if let Some(b) = b {
                    p.galley(egui::pos2(x + aw + PART_GAP, ay), b, lr::TEXT());
                }
                y += LINE_H;
            }
            // the arrow: all rows / back to the level before
            let arrow = egui::Rect::from_min_size(egui::pos2(rect.right() - PAD_R - ARROW, rect.top() + PAD_T - 3.0), egui::vec2(ARROW, ARROW));
            let r = ui.interact(arrow, ui.scope_id().with("info-bar-arrow"), egui::Sense::click());
            let fill = if r.hovered() { lr::HOVER_FILL() } else if open { lr::ICON_BTN_ON() } else { egui::Color32::TRANSPARENT };
            p.rect_filled(arrow, lr::RADIUS_INNER, fill);
            let fg = if r.hovered() || open { lr::TEXT_STRONG() } else { lr::TEXT_DIM() };
            lr::paint_icon(p, egui::Rect::from_center_size(arrow.center(), egui::vec2(12.0, 12.0)), if open { lr::Icon::CaretUp } else { lr::Icon::CaretDown }, fg);
            lr::hover_tip(ui, &r, &tip);
            r.clicked()
        });
        if area.inner {
            self.info_level = arrow_level(level, &mut self.info_level_before);
        }
        self.info_bar_rect = Some(area.response.rect);
    }
}

/// The file's kind for the bar's last row: "NEF · RAW", "X3F · Foveon-RAW", "JPEG" …
/// The exposure row with the compensation appended ("1/160 s · f/9 · ISO 64 · +0,7 EV"); 0 EV is left out.
pub fn with_compensation(exposure: Option<String>, comp: Option<f64>) -> Option<String> {
    let comp = comp.map(crate::exposure_comp::text).filter(|t| t != "0 EV");
    match (exposure, comp) {
        (Some(e), Some(c)) => Some(format!("{e} · {c}")),
        (e, c) => e.or(c),
    }
}

fn format_of(path: &std::path::Path) -> Option<String> {
    let ext = path.extension()?.to_string_lossy().to_uppercase();
    Some(match engine::image_kind::from_extension(&ext) {
        engine::image_kind::ImageKind::Foveon => crate::trf!("{a} · Foveon-RAW", a = ext),
        engine::image_kind::ImageKind::Raw => format!("{ext} · RAW"),
        _ if ext == "JPG" => "JPEG".to_string(),
        _ => ext,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposure_of_other_cameras_gets_the_decimal_mark_of_the_language() {
        use crate::menu::i18n::{locale::TestLanguage, Language};
        let _de = TestLanguage::set(Language::De);
        assert_eq!("1/200 s · f/7.1 · 26 mm".de_comma(), "1/200 s · f/7,1 · 26 mm");
        drop(_de);
        let _en = TestLanguage::set(Language::En);
        assert_eq!("1.3 s · f/7.1".de_comma(), "1.3 s · f/7.1");
    }

    #[test]
    fn i_steps_through_one_two_four_rows_and_off() {
        let mut l = 1;
        let mut seen = Vec::new();
        for _ in 0..4 {
            seen.push(rows_at(l));
            l = next_level(l);
        }
        assert_eq!(seen, [1, 2, 4, 0]);
        assert_eq!(l, 1, "after off: one row again");
    }

    #[test]
    fn arrow_opens_all_rows_and_goes_back_to_the_level_before() {
        let mut before = 0;
        assert_eq!(arrow_level(1, &mut before), 3);
        assert_eq!(arrow_level(3, &mut before), 1);
        assert_eq!(arrow_level(2, &mut before), 3);
        assert_eq!(arrow_level(3, &mut before), 2);
        // opened with I (no level remembered from the arrow): closing gives one row
        let mut none = 0;
        assert_eq!(arrow_level(3, &mut none), 1);
    }

    #[test]
    fn compensation_is_appended_unless_zero() {
        let e = Some("1/160 s · f/9".to_string());
        assert_eq!(with_compensation(e.clone(), Some(2.0 / 3.0)).as_deref(), Some(format!("1/160 s · f/9 · {}", crate::exposure_comp::text(2.0 / 3.0)).as_str()));
        assert_eq!(with_compensation(e.clone(), Some(0.0)), e);
        assert_eq!(with_compensation(e.clone(), None), e);
        assert_eq!(with_compensation(None, Some(-1.0)).as_deref(), Some("−1 EV"));
    }

    #[test]
    fn rows_per_level() {
        let r = |l| rows(l, "DSC_1.NEF", Some("NIKON D850"), Some("1/160 s · f/9 · ISO 64"), Some("35 mm f/1.8"), Some("28.11.2026 13:32"), Some("8256 × 5504"), Some("NEF · RAW"));
        assert!(r(0).is_empty());
        assert_eq!(r(1), vec![Row::new("1/160 s · f/9 · ISO 64", "")]);
        let two = r(2);
        assert_eq!(two.len(), 2);
        assert!(two[0].strong && two[0].a == "DSC_1.NEF" && two[0].b == "NIKON D850");
        let four = r(3);
        assert_eq!(four.len(), 4);
        assert_eq!((four[2].a.as_str(), four[2].b.as_str()), ("35 mm f/1.8", "28.11.2026 13:32"));
        assert_eq!((four[3].a.as_str(), four[3].b.as_str()), ("8256 × 5504", "NEF · RAW"));
        // still loading, nothing known yet: the name instead of an empty bar
        assert_eq!(rows(1, "X.ARW", None, None, None, None, None, None)[0].a, "X.ARW");
    }

    #[test]
    fn name_left_out_when_the_filmstrip_header_shows_it() {
        // the camera starts the first row, nothing else moves
        let two = rows(2, "", Some("NIKON D850"), Some("1/160 s"), None, None, None, None);
        assert_eq!(two, vec![Row::new("NIKON D850", ""), Row::new("1/160 s", "")]);
        assert_eq!(rows(2, "", None, Some("1/160 s"), None, None, None, None), vec![Row::new("1/160 s", "")]);
        assert!(rows(1, "", None, None, None, None, None, None).is_empty());
        // the header row: open strip or its collapsed bar
        let v = |shown, bar| StripVisibility { no_strip: false, shown, bar }.header();
        assert!(v(true, true) && v(false, true) && v(true, false) && !v(false, false));
    }

    #[test]
    fn bar_sits_top_left_in_the_photo_and_gives_way_to_floating_fields() {
        let photo = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(800.0, 500.0));
        let clip = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
        let size = egui::vec2(300.0, 40.0);
        let r = place(photo, clip, size, &[]);
        assert_eq!(r.min, egui::pos2(106.0, 56.0));
        // zoomed: the photo is larger than the image area, the bar stays in the visible part
        let big = egui::Rect::from_min_size(egui::pos2(-500.0, -300.0), egui::vec2(3000.0, 2000.0));
        let area = egui::Rect::from_min_size(egui::pos2(270.0, 46.0), egui::vec2(780.0, 620.0));
        assert_eq!(place(big, area, size, &[]).min, egui::pos2(276.0, 52.0));
        // a floating field at the top left: right of it
        let field = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(280.0, 300.0));
        let r = place(photo, clip, size, &[field]);
        assert!(r.left() >= field.right() + 6.0 && !r.intersects(field), "{r:?}");
        // no room beside it: below it
        let wide = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(700.0, 100.0));
        let r = place(photo, clip, size, &[wide]);
        assert!(r.top() >= wide.bottom() + 6.0 && r.left() == 106.0, "{r:?}");
    }
}
