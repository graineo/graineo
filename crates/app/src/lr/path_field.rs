//! Folder field of the card windows (design "Gestaltung Export- und Import-Fenster"): a well with a folder symbol (a
//! drive symbol on another volume), the path as breadcrumbs "~ › Bilder › Export" (the last name strong, the home
//! folder as "~"; cut from the left with "…" when narrow, the full path as tooltip) and a "Ändern …" button at the
//! right end. The plain read-only path of the settings stays [`super::path_field`].

use super::*;

/// Height of the field.
pub const FOLDER_FIELD_H: f32 = 32.0;

/// What a [`folder_field`] reported.
pub struct FolderField {
    pub field: egui::Response,
    /// the button at the right was clicked
    pub change: bool,
}

/// A crumb of a path: the names from the root, the home folder as "~", a volume as its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crumbs {
    /// the first crumb is a volume other than the start volume (drive symbol)
    pub volume: bool,
    pub names: Vec<String>,
}

/// The crumbs of `path` ("/Users/x/Bilder" with home "/Users/x" → ["~", "Bilder"]; "/Volumes/NAS/Fotos" → volume,
/// ["NAS", "Fotos"]).
pub fn crumbs(path: &std::path::Path, home: Option<&std::path::Path>) -> Crumbs {
    if let Some(rest) = home.and_then(|h| path.strip_prefix(h).ok()) {
        let mut names = vec!["~".to_string()];
        names.extend(rest.components().filter_map(|c| c.as_os_str().to_str().map(str::to_string)));
        return Crumbs { volume: false, names };
    }
    let all: Vec<String> = path.components().filter_map(|c| match c {
        std::path::Component::Normal(n) => n.to_str().map(str::to_string),
        std::path::Component::Prefix(p) => p.as_os_str().to_str().map(str::to_string),
        _ => None,
    }).collect();
    if all.first().is_some_and(|f| f == "Volumes") && all.len() > 1 {
        return Crumbs { volume: true, names: all[1..].to_vec() };
    }
    if all.is_empty() {
        return Crumbs { volume: false, names: vec![std::path::MAIN_SEPARATOR.to_string()] };
    }
    Crumbs { volume: false, names: all }
}

/// The folder field over `width`; `path = None` shows `empty` dimmed. `button`: German key of the button ("Ändern …").
/// `warn`: the folder cannot be reached (frame in the notice colour).
pub fn folder_field(ui: &mut egui::Ui, path: Option<&std::path::Path>, empty: &str, button: &str, warn: bool, width: f32) -> FolderField {
    let w = width.min(ui.available_width()).max(80.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, FOLDER_FIELD_H), egui::Sense::hover());
    let frame = if warn { NOTICE_FRAME() } else { CARD_FRAME() };
    ui.painter().rect(rect, RADIUS_INNER + 2.0, TILE_FILL(), Stroke::new(1.0, frame), egui::StrokeKind::Inside);
    // the button at the right end
    let font = egui::TextStyle::Button.resolve(ui.style());
    let bw = ui.painter().layout_no_wrap(crate::tr(button).to_string(), font, TEXT()).size().x + 18.0;
    let brect = egui::Rect::from_min_size(egui::pos2(rect.right() - bw - 5.0, rect.center().y - 11.0), egui::vec2(bw, 22.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(brect).layout(egui::Layout::left_to_right(egui::Align::Center)));
    let change = secondary_button_sized(&mut child, None, button, bw, 22.0).clicked();
    // the crumbs between the symbol and the button
    let crumbs = path.map(|p| crumbs(p, sysdirs::home().as_deref()));
    let icon = if crumbs.as_ref().is_some_and(|c| c.volume) { LineIcon::Drive } else { LineIcon::Folder };
    let p = ui.painter().with_clip_rect(rect.shrink(1.0));
    let cy = rect.center().y;
    line_icon(&p, egui::Rect::from_center_size(egui::pos2(rect.left() + 16.0, cy), egui::vec2(14.0, 14.0)), icon, if warn { STATE_WARN() } else { TEXT_DIM() });
    let x0 = rect.left() + 30.0;
    let room = (brect.left() - 8.0 - x0).max(20.0);
    let font = egui::FontId::monospace(UI_SIZE);
    match &crumbs {
        None => {
            let g = p.layout_no_wrap(crate::tr(empty).to_string(), font, TEXT_DIM());
            p.galley(egui::pos2(x0, cy - g.size().y / 2.0), g, TEXT_DIM());
        }
        Some(c) => {
            let job = crumbs_job(&p, &c.names, &font, room);
            let g = p.layout_job(job);
            p.galley(egui::pos2(x0, cy - g.size().y / 2.0), g, TEXT());
        }
    }
    if let Some(path) = path {
        hover_tip(ui, &resp, &path.display().to_string());
    }
    FolderField { field: resp, change }
}

/// The crumbs as one line, cut from the left ("… › Fotos › Export") to `room`.
fn crumbs_job(p: &egui::Painter, names: &[String], font: &egui::FontId, room: f32) -> egui::text::LayoutJob {
    let build = |from: usize| {
        let mut job = egui::text::LayoutJob::default();
        let fmt = |c: Color32| egui::TextFormat { font_id: font.clone(), color: c, ..Default::default() };
        if from > 0 {
            job.append("…", 0.0, fmt(TEXT_DIM()));
            job.append("›", 6.0, fmt(DIMMED()));
        }
        for (k, n) in names.iter().enumerate().skip(from) {
            let last = k + 1 == names.len();
            if k > from {
                job.append("›", 6.0, fmt(DIMMED()));
            }
            let lead = if k > from || from > 0 { 6.0 } else { 0.0 };
            job.append(n, lead, egui::TextFormat { font_id: if last { semibold(UI_SIZE) } else { font.clone() }, color: if last { TEXT_STRONG() } else { TEXT_DIM() }, ..Default::default() });
        }
        job
    };
    let mut from = 0;
    while from + 1 < names.len() && p.layout_job(build(from)).size().x > room {
        from += 1;
    }
    let mut job = build(from);
    job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    job
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn crumbs_of_home_volume_and_root() {
        let home = Path::new("/Users/x");
        assert_eq!(crumbs(Path::new("/Users/x/Bilder/Export"), Some(home)).names, ["~", "Bilder", "Export"]);
        let nas = crumbs(Path::new("/Volumes/NAS/Fotos"), Some(home));
        assert!(nas.volume);
        assert_eq!(nas.names, ["NAS", "Fotos"]);
        assert_eq!(crumbs(Path::new("/tmp/out"), Some(home)).names, ["tmp", "out"]);
    }
}
