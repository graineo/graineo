//! The slider "Lichter zurückholen" of the tone section ([`develop::highlight_return`]): 0 is off, its neutral value is the
//! strength measured on the photo, shown with "Auto" after the name. Where the photo has nothing too bright with its
//! present settings, the slider is locked and says so.

use develop::highlight_return::{self as hr, HighlightReturn, Shown};
use develop::Settings;
use eframe::egui;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub const LABEL: &str = "Lichter zurückholen";
const HINT: &str = "Holt zu helle Stellen zurück, die sonst weiß wären";

thread_local! {
    /// The photo whose sliders are drawn and what is known of it (the register draws from the settings alone).
    static PHOTO: RefCell<(PathBuf, Option<Shown>)> = const { RefCell::new((PathBuf::new(), None)) };
}

/// Every frame before the sliders of the photo at `path` are drawn. While the end of a new film is being computed, the
/// last answer of the photo stays. In the browser the camera data is out of reach: the slider then says nothing and is
/// always usable.
pub fn of_photo(ctx: &egui::Context, path: &Path, doc: engine::DocId, s: &Settings) {
    let film_unknown = s.film.is_active() && develop::film::known_white_level(&s.film).is_none();
    if film_unknown {
        look_up_film(ctx, s);
    }
    PHOTO.with(|p| {
        let mut p = p.borrow_mut();
        if p.0 != path {
            *p = (path.to_path_buf(), None);
        }
        if !film_unknown {
            p.1 = engine::docs::get(doc).and_then(|e| e.cal).and_then(|cal| hr::shown(path, &cal, s));
        }
    });
}

/// Computes where the film of `s` ends, one film at a time.
fn look_up_film(ctx: &egui::Context, s: &Settings) {
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    let (ctx, film) = (ctx.clone(), s.film.clone());
    sysdirs::thread::spawn(move || {
        develop::film::white_level(&film);
        RUNNING.store(false, Ordering::Release);
        ctx.request_repaint();
    });
}

/// The slider in percent and its neutral value. An unmeasured photo shows 0 until its first development.
fn values(choice: Option<HighlightReturn>, photo: Option<Shown>) -> (f64, f64) {
    let auto = photo.map_or(0.0, |p| f64::from((p.auto * 100.0).round()));
    let value = match choice {
        None => 0.0,
        Some(HighlightReturn::Auto) => auto,
        Some(HighlightReturn::Own(v)) => f64::from(v) * 100.0,
    };
    (value, auto)
}

/// Nothing to bring back. A value of one's own stays usable, so that it can be taken back.
fn nothing_there(s: &Settings, photo: Option<Shown>) -> bool {
    photo.is_some_and(|p| !p.too_bright) && !matches!(s.highlight_return, Some(HighlightReturn::Own(_)))
}

/// Can the picture of the slider ([`develop::reveal::Reveal::HighlightReturn`]) be shown: the slider is usable and the photo
/// measured.
pub fn can_show(s: &Settings) -> bool {
    PHOTO.with(|p| {
        let p = p.borrow();
        p.1.is_some() && !nothing_there(s, p.1) && !develop::quattro::is_classic_cached(&p.0)
    })
}

/// Pretends a photo of which `shown` is known.
#[cfg(test)]
pub(crate) fn pretend(shown: Option<Shown>) {
    PHOTO.with(|p| *p.borrow_mut() = (PathBuf::from("photo.X3F"), shown));
}

/// Draws the slider. Returns: changed.
pub fn slider(ui: &mut egui::Ui, s: &mut Settings) -> bool {
    let (classic, photo) = PHOTO.with(|p| {
        let p = p.borrow();
        (develop::quattro::is_classic_cached(&p.0), p.1)
    });
    let lock = if classic {
        Some(crate::tr("Nur für Merrill und Quattro").to_string())
    } else {
        nothing_there(s, photo).then(|| crate::tr("Keine zu hellen Stellen").to_string())
    };
    let usable = lock.is_none();
    crate::lr::locked(ui, lock.as_deref(), |ui| {
        let choice = if classic { None } else { hr::choice(s) };
        let (mut v, auto) = values(choice, photo);
        let is_auto = matches!(choice, Some(HighlightReturn::Auto));
        let (left, top) = (ui.cursor().left(), ui.cursor().top());
        let moved = crate::lr::slider_hint(ui, LABEL, &mut v, 0.0..=100.0, auto, 1.0, HINT);
        if is_auto {
            let cell = crate::lr::slider_switch_cell(ui.painter(), left, top, LABEL, false);
            ui.painter().text(cell.left_center(), egui::Align2::LEFT_CENTER, crate::tr("Auto"), egui::TextStyle::Small.resolve(ui.style()), crate::lr::TEXT_DIM());
        }
        // a double-click also where the value stands on the automatic one already
        let double = ui.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary));
        let over = ui.rect_contains_pointer(egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(ui.max_rect().right(), ui.cursor().top())));
        if usable && double && over && v == auto {
            let was = s.highlight_return;
            hr::set_auto(s);
            return was != s.highlight_return || moved;
        }
        if moved {
            hr::set_own(s, (v / 100.0) as f32);
        }
        moved
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(auto: f32, too_bright: bool) -> Option<Shown> {
        Some(Shown { auto, too_bright })
    }

    #[test]
    fn neutral_is_what_the_photo_says() {
        assert_eq!(values(Some(HighlightReturn::Auto), photo(0.584, true)), (58.0, 58.0));
        assert_eq!(values(Some(HighlightReturn::Own(0.0)), photo(0.584, true)), (0.0, 58.0));
        assert_eq!(values(None, photo(0.584, true)), (0.0, 58.0));
        assert_eq!(values(Some(HighlightReturn::Auto), None), (0.0, 0.0));
    }

    #[test]
    fn locked_only_where_nothing_is_too_bright_and_nothing_is_set() {
        let mut s = Settings::default();
        assert!(!nothing_there(&s, None), "not measured yet");
        assert!(!nothing_there(&s, photo(0.0, true)));
        assert!(nothing_there(&s, photo(0.0, false)));
        hr::set_own(&mut s, 0.4);
        assert!(!nothing_there(&s, photo(0.0, false)), "a set value can be taken back");
    }
}
