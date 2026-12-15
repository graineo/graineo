//! Notices of the import window (design "Import- und Export-Fenster entschlackt"): only what stops the start without a
//! hand, each one a notice line (`lr::notice_line`) with one sentence and exactly one remedy as a button: no or no
//! reachable target, too little room, a mode the source does not allow, an unreachable second copy. These notices block
//! the gold button (except the second copy). Everything else is a quiet number or a tooltip, never a notice. At most
//! [`MAX_SHOWN`] lines; the others follow when the first are dealt with.

use super::*;

/// Most lines shown at once.
const MAX_SHOWN: usize = 2;

/// What the button of a notice does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Remedy {
    /// open the folder dialog for the target
    Target,
    /// no second copy
    NoBackup,
    /// choose "Kopieren"
    Copy,
}

pub(super) struct Hint {
    /// the sentence (translated)
    pub text: String,
    /// German key of the button and what it does
    pub remedy: (&'static str, Remedy),
}

/// The notices of the current choice.
pub(super) fn collect(imp: &Import, f: &Frame) -> Vec<Hint> {
    let mut v = Vec::new();
    if imp.scanning || imp.source.is_none() || imp.cand.is_empty() {
        return v;
    }
    let mut warn = |text: String, remedy: (&'static str, Remedy)| v.push(Hint { text, remedy });
    if f.reason == Some(MODE_NOT_ALLOWED) {
        let why = if camera::is_camera(imp.source.as_deref()) { "Von der Kamera wird immer kopiert." } else { "Von einer Karte wird immer kopiert." };
        warn(crate::tr(why).to_string(), ("Kopieren wählen", Remedy::Copy));
    }
    if imp.mode != Mode::InPlace {
        match (&imp.target, &imp.target_missing) {
            (None, Some(_)) => warn(crate::tr("Ziel nicht erreichbar").to_string(), ("Anderer Ordner …", Remedy::Target)),
            (None, None) => warn(crate::tr("Kein Ziel").to_string(), ("Ordner wählen …", Remedy::Target)),
            (Some(_), _) if f.target_gone => warn(crate::tr("Ziel nicht erreichbar").to_string(), ("Anderer Ordner …", Remedy::Target)),
            _ => {}
        }
        let need = imp.chosen_tally().bytes;
        if let Some(fr) = side::target_free(imp).filter(|fr| *fr < need) {
            warn(crate::trf!("Zu wenig Platz: {a} frei, {b} nötig", a = dialog::size(fr), b = dialog::size(need)), ("Anderer Ordner …", Remedy::Target));
        }
        if imp.backup.as_ref().is_some_and(|b| !crate::path_check::folder_exists(b)) {
            warn(crate::tr("Zweite Kopie nicht erreichbar").to_string(), ("Ohne zweite Kopie", Remedy::NoBackup));
        }
    }
    v
}

/// The lines (at most [`MAX_SHOWN`]) and what their buttons do.
pub(super) fn show(ui: &mut egui::Ui, imp: &mut Import, list: &[Hint], pick: &mut side::Picks) {
    let mut chosen: Option<Remedy> = None;
    for h in list.iter().take(MAX_SHOWN) {
        if lr::notice_line(ui, lr::NoticeKind::Warn, &h.text, Some(h.remedy.0)) {
            chosen = Some(h.remedy.1);
        }
    }
    match chosen {
        Some(Remedy::Target) => pick.target = true,
        Some(Remedy::NoBackup) => imp.backup = None,
        Some(Remedy::Copy) => {
            imp.mode = Mode::CopyFiles;
            imp.mode_automatic = false;
        }
        None => {}
    }
}
