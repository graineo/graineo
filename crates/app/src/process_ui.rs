//! Process version of an edit in the interface ([`develop::process`]): moving an edit computed with older kernels to the
//! current ones (a symbol in the header of the Edit tray and an entry of its menu ⋮, shown/active only while needed; for
//! a selection the library's context menu), and the fine adjustment of the colour grading that only the current
//! kernels have.

use develop::process::Camera;
use develop::{GradeFine, Settings};

use crate::lr;

/// App version that introduced the kernels of a process version (the only place that maps [`develop::process`]
/// numbers to what the interface shows). Version 1 are the kernels up to 1.6 (the field came with 1.7; stored
/// edits without it render exactly as 1.6 did).
pub fn version_label(process: u8) -> &'static str {
    match process {
        0 | develop::process::LEGACY => "1.6",
        develop::process::MODERN => "1.7",
        develop::process::V18 => "1.8",
        develop::process::V19 => "1.9",
        develop::process::V20 => "1.11",
        develop::process::V21 => "1.12.2",
        _ => "1.12.3",
    }
}

/// Display name of a process version, e.g. "Bildberechnung 1.7" ("Processing 1.7").
pub fn display_name(process: u8) -> String {
    crate::trf!("Bildberechnung {v}", v = version_label(process))
}

/// Menu entry and history name of the update: "Auf Bildberechnung 1.9 umstellen".
pub fn update_label() -> String {
    crate::trf!("Auf {name} umstellen", name = display_name(develop::process::CURRENT))
}

/// Why the update is greyed out: `n` photos (1: the photo shown) all use the current kernels already.
pub fn already_current(n: usize) -> String {
    let name = display_name(develop::process::CURRENT);
    if n > 1 {
        crate::trf!("Alle gewählten Fotos nutzen schon die {name}", name = name)
    } else {
        crate::trf!("Das Foto nutzt schon die {name}", name = name)
    }
}

/// What a menu shows for the update of the photos it belongs to.
#[derive(Debug, PartialEq)]
pub enum Offer {
    Update,
    /// greyed, with the reason
    Current(String),
    /// no entry: nothing in the newer versions reaches these cameras
    Hidden,
}

/// The entry for photos of these cameras, `outdated`: the update would change one of them.
pub fn offer(cameras: &[Camera], outdated: bool) -> Offer {
    if outdated {
        Offer::Update
    } else if cameras.contains(&Camera::Foveon) {
        Offer::Current(already_current(cameras.len()))
    } else {
        Offer::Hidden
    }
}

/// Process version of a stored edit (JSON of `graineo:DevelopSettings` / the library): only the field is read; an
/// edit without it is version 1 ([`develop::process::legacy`]).
pub fn stored_process(json: &str) -> Option<u8> {
    #[derive(serde::Deserialize)]
    struct Stored {
        #[serde(default = "develop::process::legacy")]
        process: u8,
    }
    serde_json::from_str::<Stored>(json).ok().map(|s| s.process)
}

/// The changes that reach a photo by its camera name as the library stores it.
pub fn camera_of(name: &str) -> Camera {
    match crate::sigma_refresh::group_of(name, None) {
        None => Camera::Other,
        Some(crate::sigma_refresh::Group::Classic) => Camera::Classic,
        Some(_) => Camera::Foveon,
    }
}

/// Would the update change one of these photos (camera and stored edit, `None`: no edit of its own, which starts on
/// the current kernels)?
pub fn any_outdated(photos: impl IntoIterator<Item = (Camera, Option<String>)>) -> bool {
    photos.into_iter().filter_map(|(c, json)| Some((c, serde_json::from_str::<Settings>(&json?).ok()?))).any(|(c, s)| develop::process::outdated_for(&s, c))
}

/// [`any_outdated`] for the photos `key` (file and copy), computed by `compute` at most once a second while the key
/// stays the same (a context menu is drawn every frame; a large selection would read every stored edit each time).
pub fn cached_outdated(key: &[(i64, Option<String>)], compute: impl FnOnce() -> bool) -> bool {
    use std::hash::{Hash, Hasher};
    thread_local!(static LAST: std::cell::Cell<Option<(u64, sysdirs::clock::Instant, bool)>> = const { std::cell::Cell::new(None) });
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut h);
    let k = h.finish();
    if let Some((lk, at, v)) = LAST.with(|l| l.get()) {
        if lk == k && at.elapsed() < std::time::Duration::from_secs(1) {
            return v;
        }
    }
    let v = compute();
    LAST.with(|l| l.set(Some((k, sysdirs::clock::Instant::now(), v))));
    v
}

/// The edit moved to the current kernels; everything else stays.
pub fn updated(s: &Settings) -> Settings {
    Settings { process: develop::process::CURRENT, ..s.clone() }
}

/// Symbol in the header of the Edit tray, only while the photo has an older process version: nothing is allocated
/// otherwise, and as the header lays out its buttons from the right, the others keep their places. Returns the click;
/// the update is one step in the history ([`crate::App::update_process_one`], ⌘Z takes it back).
pub fn head_button(ui: &mut egui::Ui, s: &Settings, camera: Camera, enabled: bool) -> bool {
    if !develop::process::outdated_for(s, camera) {
        return false;
    }
    let r = lr::ghost_icon_button(ui, lr::Icon::ArrowCircleUp, lr::ICON_BUTTON, 15.0, false, enabled);
    lr::hover_tip(ui, &r, &update_label());
    r.clicked() && enabled
}

/// Entry of the menu ⋮ in the header of the editing trays ([`offer`]).
pub fn menu_entry(ui: &mut egui::Ui, s: &Settings, camera: Camera) -> bool {
    match offer(&[camera], develop::process::outdated_for(s, camera)) {
        Offer::Hidden => false,
        Offer::Update => lr::menu_item_icon_why(ui, lr::Icon::ArrowCircleUp, &update_label(), true, ""),
        Offer::Current(why) => lr::menu_item_icon_why(ui, lr::Icon::ArrowCircleUp, &update_label(), false, &why),
    }
}

/// "Feineinstellung" of the colour grading (closed at first): brilliance and saturation per tonal range, transition.
pub fn grade_fine(ui: &mut egui::Ui, f: &mut GradeFine) {
    let reset = lr::subheading_fold(ui, "Feineinstellung", |ui| {
        let names = [("Brillanz Schatten", "Sättigung Schatten"), ("Brillanz Mitte", "Sättigung Mitte"), ("Brillanz Lichter", "Sättigung Lichter")];
        for (i, (b, _)) in names.iter().enumerate() {
            let mut v = f.brilliance[i] as f64;
            if lr::slider_hint(ui, b, &mut v, -1.0..=1.0, 0.0, 0.01, "Hebt oder senkt die Helligkeit dieses Tonbereichs") {
                f.brilliance[i] = v as f32;
            }
        }
        for (i, (_, sat)) in names.iter().enumerate() {
            let mut v = f.saturation[i] as f64;
            if lr::slider_hint(ui, sat, &mut v, -1.0..=1.0, 0.0, 0.01, "Sättigung in diesem Tonbereich, wahrnehmungsgleich und im Farbraum gehalten") {
                f.saturation[i] = v as f32;
            }
        }
        let mut t = f.transition as f64;
        if lr::slider_hint(ui, "Übergang", &mut t, -1.0..=1.0, 0.0, 0.01, "− weicher, + härterer Übergang zwischen Schatten, Mitte und Lichtern") {
            f.transition = t as f32;
        }
    });
    if reset {
        *f = GradeFine::default();
    }
}

/// "Übergang" of the colour grading as a slider of its own (circle view, "Alle Bereiche"); greyed out before process 2.
pub fn grade_transition(ui: &mut egui::Ui, s: &mut Settings) {
    let modern = develop::process::modern(s);
    ui.add_enabled_ui(modern, |ui| {
        let mut t = s.grade_fine.transition as f64;
        if lr::slider_hint(ui, "Übergang", &mut t, -1.0..=1.0, 0.0, 0.01, "− weicher, + härterer Übergang zwischen Schatten, Mitte und Lichtern (ab Bildberechnung 1.7)") {
            s.grade_fine.transition = t as f32;
        }
    });
}

/// "Feineinstellung" of the circle view: only the saturation per tonal range (luminance and transition stand above).
pub fn grade_fine_saturation(ui: &mut egui::Ui, f: &mut GradeFine) {
    let reset = lr::subheading_fold(ui, "Feineinstellung", |ui| {
        for (i, sat) in ["Sättigung Schatten", "Sättigung Mitte", "Sättigung Lichter"].iter().enumerate() {
            let mut v = f.saturation[i] as f64;
            if lr::slider_hint(ui, sat, &mut v, -1.0..=1.0, 0.0, 0.01, "Sättigung in diesem Tonbereich, wahrnehmungsgleich und im Farbraum gehalten") {
                f.saturation[i] = v as f32;
            }
        }
    });
    if reset {
        f.saturation = [0.0; 3];
    }
}

impl crate::App {
    /// "Auf Bildberechnung 1.8 umstellen" for one photo (menu ⋯ of the photo toolbar): one undoable step.
    /// The changes since 1.9 that reach photo `i` ([`develop::process::outdated_for`]).
    pub(crate) fn process_camera(&self, i: usize) -> Camera {
        let path = &self.entries[i].path;
        if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("x3f") || e.eq_ignore_ascii_case("x3i")) {
            Camera::Other
        } else if develop::quattro::is_classic_cached(path) {
            Camera::Classic
        } else {
            Camera::Foveon
        }
    }

    pub(crate) fn update_process_one(&mut self, i: usize) {
        let cmd = crate::history::Command::new(crate::history::Hint::process());
        if self.settings_command(&[i], cmd, updated) > 0 {
            self.status = crate::trf!("Auf {name} umgestellt", name = display_name(develop::process::CURRENT));
        }
    }

    /// "Auf Bildberechnung 1.8 umstellen" for every selected photo (library context menu): one ⌘Z for all.
    pub(crate) fn update_process_selection(&mut self) {
        let (targets, unreachable) = self.without_unreachable(self.selection());
        let cmd = crate::history::Command::new(crate::history::Hint::process());
        let n = self.settings_command(&targets, cmd, updated);
        self.status = if unreachable > 0 {
            crate::trf!("Auf {name} umgestellt; {a} übersprungen: Original nicht erreichbar", name = display_name(develop::process::CURRENT), a = unreachable)
        } else {
            crate::trf!("{n} Fotos auf {name} umgestellt", n = n, name = display_name(develop::process::CURRENT))
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_is_offered_only_to_cameras_it_reaches() {
        assert_eq!(offer(&[Camera::Other, Camera::Classic], false), Offer::Hidden);
        assert_eq!(offer(&[Camera::Other], true), Offer::Update, "edits before 1.8 differ for every camera");
        assert!(matches!(offer(&[Camera::Other, Camera::Foveon], false), Offer::Current(_)));
    }

    #[test]
    fn process_names_follow_the_app_version() {
        assert_eq!(version_label(develop::process::LEGACY), "1.6");
        assert_eq!(version_label(develop::process::MODERN), "1.7");
        assert_eq!(version_label(develop::process::V18), "1.8");
        assert_eq!(version_label(develop::process::V19), "1.9");
        assert_eq!(version_label(develop::process::V20), "1.11");
        assert_eq!(version_label(develop::process::V21), "1.12.2");
        assert_eq!(version_label(develop::process::CURRENT), "1.12.3");
        assert!(display_name(develop::process::MODERN).ends_with(" 1.7"));
        assert!(update_label().contains("1.12.3"));
    }

    /// New and unedited photos start on the current kernels; only Lightroom hand-overs stay on process 1.
    #[test]
    fn new_photos_start_current_lightroom_stays_legacy() {
        let fresh = crate::sidecar::reset(develop::View::Developed, std::path::Path::new("a.CR3"));
        assert_eq!(crate::camera_defaults::start_values(&fresh, None, true).process, develop::process::CURRENT);
        let sigma = crate::sidecar::reset(develop::View::Developed, std::path::Path::new("a.X3F"));
        assert_eq!(sigma.process, develop::process::CURRENT);
        assert_eq!(rawdev::lightroom::LIGHTROOM_PROCESS, develop::process::LEGACY);
    }

    /// Room the symbol of the Edit header takes for an edit of process version `process` (drawn the way the header
    /// draws its buttons, from the right), and whether a click went through.
    fn head_symbol(process: u8, click: bool) -> (f32, bool) {
        let ctx = eframe::egui::Context::default();
        crate::lr::apply_theme(&ctx);
        let s = Settings { process, ..Settings::default() };
        let screen = eframe::egui::Rect::from_min_size(eframe::egui::Pos2::ZERO, eframe::egui::vec2(320.0, 100.0));
        let (mut width, mut clicked) = (0.0, false);
        // where the symbol lies (measured in the first frame): pointer there, pressed, released
        let mut at = eframe::egui::Pos2::ZERO;
        for frame in 0..5 {
            let at_now = at;
            let button = |pressed| eframe::egui::Event::PointerButton { pos: at_now, button: eframe::egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            let events = match frame {
                1 if click => vec![eframe::egui::Event::PointerMoved(at_now)],
                2 if click => vec![button(true)],
                3 if click => vec![button(false)],
                _ => vec![],
            };
            let input = eframe::egui::RawInput { time: Some(frame as f64 * 0.05), screen_rect: Some(screen), events, ..Default::default() };
            crate::ui_test::run(&ctx, input, |ui| {
                ui.with_layout(eframe::egui::Layout::right_to_left(eframe::egui::Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let (right, top) = (ui.cursor().right(), ui.cursor().top());
                    clicked |= head_button(ui, &s, Camera::Foveon, true);
                    width = right - ui.cursor().right();
                    at = eframe::egui::pos2(right - lr::ICON_BUTTON / 2.0, top + lr::ICON_BUTTON / 2.0);
                });
            });
        }
        (width, clicked)
    }

    /// 1.8.0 drew the hint after the sections of the Edit tray, where the column of cards (1.8) no longer showed it: an
    /// older edit now gets the symbol in the header, a current one takes no room there (the other buttons stay put).
    #[test]
    fn head_symbol_only_for_older_process_versions() {
        for p in [develop::process::LEGACY, develop::process::MODERN] {
            let (w, clicked) = head_symbol(p, true);
            assert!(w >= lr::ICON_BUTTON - 0.5, "process {p}: symbol shown ({w})");
            assert!(clicked, "process {p}: a click updates");
        }
        let (w, clicked) = head_symbol(develop::process::CURRENT, true);
        assert_eq!(w, 0.0, "current process: nothing allocated");
        assert!(!clicked);
    }

    /// The library's context menu is active only while one photo it acts on has an older stored edit.
    #[test]
    fn stored_edits_decide_whether_the_update_is_offered() {
        assert_eq!(stored_process(r#"{"exposure":0.2}"#), Some(develop::process::LEGACY));
        assert_eq!(stored_process(r#"{"readerFormat":3,"process":3,"exposure":0.2}"#), Some(develop::process::V18));
        assert_eq!(stored_process("kaputt"), None);
        let offered = |camera, json: &str| any_outdated([(Camera::Foveon, None), (camera, Some(json.to_string()))]);
        let all = [Camera::Other, Camera::Classic, Camera::Foveon];
        for camera in all {
            assert!(!offered(camera, r#"{"process":7}"#), "unedited and current photos: nothing to do");
            assert!(offered(camera, r#"{"process":3}"#), "1.8 edits are offered the update");
            assert!(offered(camera, "{}"));
            assert!(!offered(camera, r#"{"process":6,"highlightReturn":0.0}"#));
        }
        // the highlights come back by themselves only on Merrill, SD1 and Quattro
        assert_eq!(all.map(|c| offered(c, r#"{"process":6}"#)), [false, false, true]);
        // local Shadows and Highlights: every Sigma camera
        assert_eq!(all.map(|c| offered(c, r#"{"process":5,"shadow":0.4,"highlightReturn":0.0}"#)), [false, true, true]);
        assert_eq!(["X-T5", "SD14", "SIGMA DP2 Merrill", "SIGMA SD1", "sd Quattro H"].map(camera_of), [Camera::Other, Camera::Classic, Camera::Foveon, Camera::Foveon, Camera::Foveon]);
        assert!(already_current(1).contains("1.12.3") && already_current(4).contains("1.12.3") && already_current(1) != already_current(4));
    }

    /// Updating changes only the process version; an edit already current is left out of the command (no empty step).
    #[test]
    fn update_changes_only_the_process_and_skips_current_photos() {
        let old = Settings { process: develop::process::LEGACY, exposure: 0.7, ..Settings::default() };
        let new = updated(&old);
        assert_eq!(new.process, develop::process::CURRENT);
        assert_eq!(Settings { process: develop::process::LEGACY, ..new.clone() }, old);
        let items = vec![(1, None, old.clone()), (2, None, Settings::default()), (3, Some("Kopie 1".to_string()), old.clone())];
        let changes = crate::settings_group::plan(&items, updated);
        assert_eq!(changes.iter().map(|c| c.image).collect::<Vec<_>>(), vec![1, 3]);
        // undo puts the "before" back: process 1 again
        assert!(changes.iter().all(|c| c.before.process == develop::process::LEGACY && c.after.process == develop::process::CURRENT));
    }
}
