//! A resolved example path (concept import/export, section 5, "Pfad"): the fixed part (target folder) in [`TEXT_DIM`],
//! the parts a pattern makes in [`TEXT_STRONG`] with a dotted line under them, so one sees what the placeholders
//! produce. Too long: cut from the left with "…" (the end – the new folders and the file name – stays readable); the
//! whole path as tooltip. Never a field, never a frame (information).

use super::*;

/// One piece of a shown path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathPart {
    pub text: String,
    /// made by a placeholder (strong, dotted underline) instead of fixed text
    pub generated: bool,
}

impl PathPart {
    pub fn fixed(t: impl Into<String>) -> PathPart {
        PathPart { text: t.into(), generated: false }
    }
    pub fn generated(t: impl Into<String>) -> PathPart {
        PathPart { text: t.into(), generated: true }
    }
}

/// The parts that fit into `max` (width of a text from `width`), cut from the left: whole characters are dropped from
/// the front and "…" put before the rest. Unchanged if everything fits.
pub fn cut_left(parts: &[PathPart], max: f32, width: impl Fn(&str) -> f32) -> Vec<PathPart> {
    let all: String = parts.iter().map(|p| p.text.as_str()).collect();
    if width(&all) <= max {
        return parts.to_vec();
    }
    // characters with the part they belong to, dropped from the front until "…" + rest fits
    let chars: Vec<(char, bool)> = parts.iter().flat_map(|p| p.text.chars().map(move |c| (c, p.generated))).collect();
    let mut start = 0;
    while start < chars.len() {
        let rest: String = chars[start..].iter().map(|c| c.0).collect();
        if width(&format!("…{rest}")) <= max {
            break;
        }
        start += 1;
    }
    let mut out = vec![PathPart::fixed("…")];
    for &(c, g) in &chars[start..] {
        let only_ellipsis = out.len() == 1;
        match out.last_mut() {
            Some(last) if last.generated == g && !only_ellipsis => last.text.push(c),
            _ => out.push(PathPart { text: c.to_string(), generated: g }),
        }
    }
    out
}

/// The path on one line of the available width (or `max_w`, if smaller).
pub fn path_preview(ui: &mut egui::Ui, parts: &[PathPart], max_w: f32) -> egui::Response {
    let font = egui::FontId::monospace(11.0);
    let w = ui.available_width().min(max_w);
    let painter = ui.painter().clone();
    let measure = |t: &str| painter.layout_no_wrap(t.to_string(), font.clone(), TEXT()).size().x;
    let shown = cut_left(parts, w, measure);
    let cut = shown.len() != parts.len() || shown.iter().zip(parts).any(|(a, b)| a != b);
    let mut job = egui::text::LayoutJob::default();
    for p in &shown {
        let color = if p.generated { TEXT_STRONG() } else { TEXT_DIM() };
        job.append(&p.text, 0.0, egui::TextFormat { font_id: font.clone(), color, ..Default::default() });
    }
    let g = painter.layout_job(job);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, g.size().y + 4.0), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let origin = egui::pos2(rect.left(), rect.top());
        // dotted line under the generated parts (per laid-out section)
        let y = origin.y + g.size().y + 1.5;
        let mut x = origin.x;
        for part in &shown {
            let pw = measure(&part.text);
            if part.generated {
                let mut dx = x;
                while dx < x + pw {
                    p.circle_filled(egui::pos2(dx + 0.75, y), 0.75, TEXT_DIM());
                    dx += 3.0;
                }
            }
            x += pw;
        }
        p.galley(origin, g, TEXT());
    }
    if cut {
        let all: String = parts.iter().map(|p| p.text.as_str()).collect();
        hover_tip(ui, &resp, &all);
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(t: &str) -> f32 {
        t.chars().count() as f32
    }

    #[test]
    fn fits_unchanged() {
        let p = vec![PathPart::fixed("/Fotos/"), PathPart::generated("2026")];
        assert_eq!(cut_left(&p, 20.0, w), p);
    }

    #[test]
    fn cut_from_the_left_keeps_the_end_and_its_kinds() {
        let p = vec![PathPart::fixed("/Volumes/Fotos/"), PathPart::generated("2026/2026-12-14"), PathPart::fixed("/DP3M0454.X3F")];
        let c = cut_left(&p, 20.0, w);
        let s: String = c.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(s.chars().count(), 20);
        assert!(s.starts_with('…') && s.ends_with("/DP3M0454.X3F"), "{s}");
        assert_eq!(c[0], PathPart::fixed("…"));
        assert!(c.iter().any(|p| p.generated && p.text.ends_with("12-14")));
    }

    #[test]
    fn nothing_fits_leaves_only_the_ellipsis() {
        let p = vec![PathPart::generated("abcdef")];
        let c = cut_left(&p, 1.0, w);
        assert_eq!(c, vec![PathPart::fixed("…")]);
    }
}
