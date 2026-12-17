//! Large folders in the browser version: at most [`MAX_PHOTOS_PER_FOLDER`] photos of each folder are mounted, files
//! the browser version cannot read are left out by the page, and one quiet note at the bottom of the window says both
//! (closable). The same note carries the hint for browsers where the web version runs worse (no Relaxed SIMD, no
//! folder access: Safari, Firefox), once per visit.
//!
//! Compiled everywhere (no `cfg` at the callers); on the desktop nothing is ever capped or noted.

use std::sync::Mutex;

use eframe::egui;

/// Photos per folder in the browser version. Measured in Chrome (17.12.2026, 252 mixed photos, scrolling the whole
/// grid): the grid itself stays small (interface ≈ 70 MB), but every photo read for a tile passes through the page's
/// I/O worker and the computing core (whole RAW file in memory, up to 40–100 MB each), and the core's memory never
/// shrinks: after one pass over 252 photos the page held ≈ 2 GB (core 1.3 GB, I/O worker up to 1.8 GB before the
/// collector ran). Safari ends a page well before that (WebKit's memory limit of the WebContent process,
/// ≈ 1.5 GB is a safe bound). 100 photos keep one pass well below it; the desktop app has no such limit.
pub const MAX_PHOTOS_PER_FOLDER: usize = 100;

/// What the last mounted folder left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Left {
    /// photos shown in the largest capped folder, and how many it holds (0, 0: none capped)
    pub shown: usize,
    pub total: usize,
    /// files the browser version cannot read (left out by the page)
    pub unsupported: usize,
}

/// The photos of a chosen folder (relative paths) with at most `max` per folder: within each folder the first by
/// name (stable, the order of the listing); returns them and what was left out.
pub fn cap_per_folder(mut files: Vec<String>, max: usize) -> (Vec<String>, Left) {
    files.sort();
    let parent = |f: &str| f.rfind('/').map_or(String::new(), |i| f[..i].to_string());
    let mut per: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for f in &files {
        *per.entry(parent(f)).or_default() += 1;
    }
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let kept: Vec<String> = files
        .into_iter()
        .filter(|f| {
            let n = seen.entry(parent(f)).or_default();
            *n += 1;
            *n <= max
        })
        .collect();
    let total = per.values().copied().filter(|n| *n > max).max().unwrap_or(0);
    (kept, Left { shown: if total > 0 { max } else { 0 }, total, unsupported: 0 })
}

/// The note now: about the last folder (closed by the user: `None`), and the browser hint.
struct Note {
    left: Option<Left>,
    browser_hint: bool,
}

static NOTE: Mutex<Note> = Mutex::new(Note { left: None, browser_hint: false });

/// A folder was mounted with `left` left out (browser).
pub fn mounted(left: Left) {
    let mut n = NOTE.lock().unwrap_or_else(|e| e.into_inner());
    n.left = (left.total > 0 || left.unsupported > 0).then_some(left);
}

/// The page found a browser where the web version runs worse (feature detection in `probe.js`: no Relaxed SIMD or
/// no folder access). Shown once per visit until closed.
pub fn browser_weaker() {
    NOTE.lock().unwrap_or_else(|e| e.into_inner()).browser_hint = true;
}

/// The lines of the note (translated); empty: nothing to show.
pub fn lines(left: Option<&Left>, browser_hint: bool) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(l) = left {
        if l.total > 0 {
            out.push(crate::trf!(
                "Dieser Ordner ist für den Browser sehr groß. Gezeigt werden die ersten {n} von {m} Fotos; öffne einen kleineren Ordner oder nutze die App.",
                n = l.shown,
                m = l.total
            ));
        }
        if l.unsupported > 0 {
            out.push(crate::trf!("{n} Dateien nicht unterstützt", n = l.unsupported));
        }
    }
    if browser_hint {
        out.push(crate::tr("In Chrome oder Edge läuft die Web-Version besser.").to_string());
    }
    out
}

/// The note at the bottom of the window, above the status line (drawn every frame; nothing when there is nothing to say). "×" closes it until
/// the next folder.
pub fn banner(ctx: &egui::Context) {
    let text = {
        let n = NOTE.lock().unwrap_or_else(|e| e.into_inner());
        lines(n.left.as_ref(), n.browser_hint)
    };
    if text.is_empty() {
        return;
    }
    let at = ctx.content_rect().center_bottom() - egui::vec2(0.0, 56.0);
    egui::Area::new(egui::Id::new("web-folder-note")).order(egui::Order::Foreground).fixed_pos(at).pivot(egui::Align2::CENTER_BOTTOM).show(ctx, |ui| {
        egui::Frame::new()
            .fill(crate::lr::PANEL())
            .stroke(egui::Stroke::new(1.0, crate::lr::RULE()))
            .corner_radius(6.0)
            .inner_margin(egui::Margin::symmetric(14, 8))
            .show(ui, |ui| {
                ui.set_max_width(560.0);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        for t in &text {
                            ui.label(egui::RichText::new(t).color(crate::lr::TEXT()));
                        }
                    });
                    let close = ui.add(egui::Button::new("×").frame(false));
                    crate::lr::hover_tip(ui, &close, crate::tr("Schließen"));
                    if close.clicked() {
                        let mut n = NOTE.lock().unwrap_or_else(|e| e.into_inner());
                        n.left = None;
                        n.browser_hint = false;
                    }
                });
            });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(n: usize, dir: &str) -> Vec<String> {
        (0..n).map(|i| format!("{dir}{i:04}.jpg")).collect()
    }

    /// A large folder keeps its first photos by name; a small folder next to it keeps all of its own.
    #[test]
    fn each_folder_keeps_its_first_photos_by_name() {
        let mut files = names(250, "");
        files.extend(names(30, "Tag 1/"));
        files.reverse();
        let (kept, left) = cap_per_folder(files, 100);
        assert_eq!(kept.len(), 130);
        assert_eq!(kept[0], "0000.jpg");
        assert_eq!(kept[99], "0099.jpg");
        assert!(kept.iter().filter(|f| f.starts_with("Tag 1/")).count() == 30);
        assert_eq!(left, Left { shown: 100, total: 250, unsupported: 0 });
    }

    /// A folder within the limit stays whole and says nothing.
    #[test]
    fn small_folders_stay_whole() {
        let (kept, left) = cap_per_folder(names(100, ""), 100);
        assert_eq!(kept.len(), 100);
        assert_eq!(left, Left::default());
        assert!(lines(Some(&left), false).is_empty());
    }

    /// The note names the limit, the unsupported files and the browser hint, each on its own line.
    #[test]
    fn note_lines() {
        let l = Left { shown: 100, total: 480, unsupported: 7 };
        let t = lines(Some(&l), true);
        assert_eq!(t.len(), 3);
        assert!(t[0].contains("100") && t[0].contains("480"));
        assert!(t[1].starts_with('7'));
    }
}
