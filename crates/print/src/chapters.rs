//! Pages of a print divided into chapters: where a chapter begins (new row or new page), where its heading stands and
//! which cells a page gets. Pure arithmetic on the grid; [`crate::layout`] draws from the result, so the preview, the
//! page raster and the files share the one page break.
//!
//! Every page has room for the rows of the grid and one heading, so a photo has the same size on all pages and a
//! heading always fits together with the first row below it. More headings on a page push rows to the next page.

use crate::layout::{RectMm, MM_PER_PT};
use crate::template::ChapterMode;

/// Size of a heading relative to the captions.
const HEADING_SCALE: f64 = 1.5;
/// Space between a heading and the photos below it.
const HEADING_GAP_MM: f64 = 1.5;

/// Text size of the headings for captions of `caption_pt`.
pub fn heading_pt(caption_pt: f64) -> f64 {
    caption_pt * HEADING_SCALE
}

/// Height of a heading with the space below it.
pub fn heading_height(caption_pt: f64) -> f64 {
    heading_line(caption_pt) + HEADING_GAP_MM
}

fn heading_line(caption_pt: f64) -> f64 {
    heading_pt(caption_pt) * MM_PER_PT * 1.2
}

/// The cells of one page with their photos (an index into the photo list; `None`: empty) and the headings above them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PagePlan {
    pub cells: Vec<(RectMm, Option<usize>)>,
    /// (top of the line, photo whose chapter begins there)
    pub headings: Vec<(f64, usize)>,
}

/// The grid the chapters flow through.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Flow {
    /// top left cell of a page without a heading above it
    pub first: RectMm,
    pub gap: [f64; 2],
    pub columns: usize,
    pub rows: usize,
    /// lower edge of the content
    pub bottom: f64,
    /// caption size the headings follow; `None`: no headings (text switched off), the chapters still break
    pub heading: Option<f64>,
    pub mode: ChapterMode,
    /// every photo on a page of its own, in all cells
    pub repeat: bool,
}

impl Flow {
    /// Pages for the photos; `titles[i]`: a chapter begins with photo i, its heading (empty: no heading).
    pub fn pages(&self, titles: &[Option<&str>]) -> Vec<PagePlan> {
        let mut pages: Vec<PagePlan> = Vec::new();
        let (line, block) = self.heading.map_or((0.0, 0.0), |pt| (heading_line(pt), heading_height(pt)));
        // the row being filled: its top, how many rows the page has, how many cells of the row are taken
        let (mut top, mut rows, mut taken) = (0.0, 0, self.columns);
        for (i, title) in titles.iter().enumerate() {
            let begins = title.is_some();
            let heading = if title.is_some_and(|t| !t.is_empty()) { block } else { 0.0 };
            for copy in 0..if self.repeat { self.columns * self.rows } else { 1 } {
                let starts = copy == 0 && begins;
                if starts || taken == self.columns || (copy == 0 && self.repeat) {
                    // the row before ends here, its other cells stay empty
                    if let Some(page) = pages.last_mut().filter(|_| rows > 0) {
                        page.cells.extend((taken..self.columns).map(|c| (self.cell(c, top), None)));
                    }
                    let heading = if starts { heading } else { 0.0 };
                    let below = top + self.first.h + if heading > 0.0 { self.gap[1].max(line) } else { self.gap[1] };
                    let new_page = pages.is_empty()
                        || (starts && self.mode == ChapterMode::NewPage)
                        || (copy == 0 && self.repeat)
                        || rows == self.rows
                        || below + heading + self.first.h > self.bottom + 1e-6;
                    let y = if new_page {
                        pages.push(PagePlan::default());
                        rows = 0;
                        self.first.y
                    } else {
                        below
                    };
                    let page = pages.last_mut().expect("a page was begun");
                    if heading > 0.0 {
                        page.headings.push((y, i));
                    }
                    top = y + heading;
                    rows += 1;
                    taken = 0;
                }
                let page = pages.last_mut().expect("a page was begun");
                page.cells.push((self.cell(taken, top), Some(i)));
                taken += 1;
            }
        }
        if let Some(page) = pages.last_mut() {
            page.cells.extend((taken..self.columns).map(|c| (self.cell(c, top), None)));
        }
        pages
    }

    fn cell(&self, column: usize, y: f64) -> RectMm {
        RectMm { x: self.first.x + column as f64 * (self.first.w + self.gap[0]), y, ..self.first }
    }
}

#[cfg(test)]
mod tests {
    use crate::layout::{layout, layout_fixed, Layout, PhotoSpec};
    use crate::template::{builtin, ChapterMode, Template};

    /// Photos in groups: (heading, number of photos); `None` = before the first chapter.
    fn photos(groups: &[(Option<&str>, usize)]) -> Vec<PhotoSpec> {
        let one = |chapter: Option<String>| PhotoSpec { width: 300, height: 200, caption: "a.jpg".into(), offset: [0.0; 2], chapter };
        groups.iter().flat_map(|(title, n)| (0..*n).map(|i| one(title.filter(|_| i == 0).map(str::to_string)))).collect()
    }

    fn sheet(mode: ChapterMode) -> Template {
        let mut t = builtin().into_iter().find(|t| t.name == "Kontaktbogen A4 5 × 6").unwrap();
        t.page.page_numbers = false;
        t.page.chapters = mode;
        t
    }

    fn counts(l: &Layout) -> Vec<usize> {
        l.pages.iter().map(|p| p.photos.len()).collect()
    }

    fn headings(l: &Layout, page: usize) -> Vec<String> {
        let large = |t: &&crate::layout::TextItem| t.size_pt > 6.0 && !t.text.ends_with(".jpg");
        l.pages[page].texts.iter().filter(large).map(|t| t.text.clone()).collect()
    }

    /// Every photo once and in order, everything inside the content, each heading directly above its photo.
    fn check(t: &Template, specs: &[PhotoSpec]) -> Layout {
        let l = layout(t, specs, None, "");
        let order: Vec<usize> = l.pages.iter().flat_map(|p| p.photos.iter().map(|q| q.photo)).collect();
        assert_eq!(order, (0..specs.len()).collect::<Vec<_>>());
        for p in &l.pages {
            assert!(!p.photos.is_empty(), "no page without photos");
            for q in &p.photos {
                assert!(q.cell.y >= l.content.y - 1e-6 && q.cell.bottom() <= l.content.bottom() + 1e-6);
                assert!((q.cell.w - l.cell_w).abs() < 1e-9 && (q.cell.h - l.cell_h).abs() < 1e-9);
                let Some(title) = &specs[q.photo].chapter else { continue };
                let above: Vec<_> = p.texts.iter().filter(|h| h.text == *title).collect();
                assert_eq!(above.len(), 1, "{title}: one heading, on the page of its first photo");
                let gap = q.cell.y - above[0].y;
                assert!(gap > 0.0 && gap <= super::heading_height(t.page.photo_info.size_pt) + 1e-6);
                assert!((q.cell.x - above[0].x).abs() < 1e-6, "the chapter begins a row");
                assert!(!p.photos.iter().any(|o| o.cell.bottom() > above[0].y + 1e-6 && o.cell.y < q.cell.y - 1e-6), "no photo under the heading");
            }
        }
        l
    }

    #[test]
    fn a_heading_begins_a_new_row() {
        let l = check(&sheet(ChapterMode::Heading), &photos(&[(None, 3), (Some("1 · Berge"), 7), (Some("2 · Meer"), 1)]));
        assert_eq!(counts(&l), [11]);
        assert_eq!(headings(&l, 0), ["1 · Berge", "2 · Meer"]);
        assert_eq!(l.pages[0].empty_cells.len(), 2 + 3 + 4, "the rest of each started row");
    }

    #[test]
    fn a_heading_never_ends_a_page() {
        // the last row of the page is free but heading and row do not fit both: the chapter begins on the next page
        for before in 1..=40 {
            let l = check(&sheet(ChapterMode::Heading), &photos(&[(Some("1 · A"), before), (Some("2 · B"), 4)]));
            assert!(l.pages.len() <= 3);
        }
        let l = check(&sheet(ChapterMode::Heading), &photos(&[(Some("1 · A"), 25), (Some("2 · B"), 4)]));
        assert_eq!(counts(&l), [25, 4]);
        assert_eq!(headings(&l, 1), ["2 · B"]);
    }

    #[test]
    fn a_chapter_longer_than_a_page_continues_without_a_heading() {
        let l = check(&sheet(ChapterMode::Heading), &photos(&[(Some("1 · A"), 70)]));
        assert_eq!(counts(&l), [30, 30, 10]);
        assert!(headings(&l, 1).is_empty() && headings(&l, 2).is_empty());
    }

    #[test]
    fn every_chapter_on_a_new_page() {
        let l = check(&sheet(ChapterMode::NewPage), &photos(&[(None, 2), (Some("1 · A"), 31), (Some("2 · B"), 1)]));
        assert_eq!(counts(&l), [2, 30, 1, 1]);
        assert_eq!(headings(&l, 3), ["2 · B"]);
        // a chapter with the first photo: no empty page before it
        assert_eq!(counts(&check(&sheet(ChapterMode::NewPage), &photos(&[(Some("1 · A"), 1)]))), [1]);
    }

    #[test]
    fn many_photos_in_many_chapters() {
        let names: Vec<String> = (1..=40).map(|i| format!("{i} · Kapitel")).collect();
        let groups: Vec<(Option<&str>, usize)> = names.iter().enumerate().map(|(i, n)| (Some(n.as_str()), 1 + i * 7 % 60)).collect();
        for mode in [ChapterMode::Heading, ChapterMode::NewPage] {
            for t in builtin().into_iter().filter(|t| !t.image.repeat_one_per_page) {
                let mut t = t;
                t.page.chapters = mode;
                check(&t, &photos(&groups));
            }
        }
    }

    #[test]
    fn off_and_unchaptered_photos_are_laid_out_as_before() {
        let (with, without) = (photos(&[(None, 3), (Some("1 · A"), 40)]), photos(&[(None, 43)]));
        for t in builtin() {
            let plain = layout(&t, &without, None, "x");
            assert_eq!(layout(&t, &with, None, "x"), plain, "{}: off", t.name);
            let mut on = t.clone();
            on.page.chapters = ChapterMode::Heading;
            assert_eq!(layout(&on, &without, None, "x"), plain, "{}: no chapters", t.name);
        }
    }

    #[test]
    fn cells_filled_by_hand_win_over_chapters() {
        let specs = photos(&[(Some("1 · A"), 3), (Some("2 · B"), 3)]);
        let fixed = [(4, Some(0))];
        let on = layout_fixed(&sheet(ChapterMode::Heading), &specs, None, "", &fixed);
        assert!(!on.by_chapters);
        assert_eq!(on, layout_fixed(&sheet(ChapterMode::Off), &specs, None, "", &fixed));
    }

    #[test]
    fn a_page_per_photo_names_the_chapter_on_its_first_page() {
        let mut t = sheet(ChapterMode::Heading);
        t.image.repeat_one_per_page = true;
        let l = layout(&t, &photos(&[(None, 1), (Some("1 · A"), 2)]), None, "");
        assert_eq!(counts(&l), [30, 30, 30]);
        assert_eq!([headings(&l, 0).len(), headings(&l, 1).len(), headings(&l, 2).len()], [0, 1, 0]);
    }

    #[test]
    fn without_text_the_chapters_still_break() {
        let mut t = sheet(ChapterMode::NewPage);
        t.page.text_off = true;
        let l = layout(&t, &photos(&[(Some("1 · A"), 2), (Some("2 · B"), 2)]), None, "");
        assert_eq!(counts(&l), [2, 2]);
        assert!(l.pages.iter().all(|p| p.texts.is_empty()));
    }

    #[test]
    fn templates_without_the_field_are_read_as_off() {
        let t = sheet(ChapterMode::Off);
        let json = t.to_json();
        assert!(!json.contains("chapters"), "a template without chapters is written as before");
        assert_eq!(Template::from_json(&json).unwrap().page.chapters, ChapterMode::Off);
        let on = sheet(ChapterMode::NewPage);
        assert_eq!(Template::from_json(&on.to_json()).unwrap(), on);
    }
}
