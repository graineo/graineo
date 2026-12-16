//! What the browser version cannot do, and why: the one table "function → available in the browser / reason".
//!
//! The browser version is the whole app without the library catalogue, in "Ordner ansehen" only, computing on the
//! CPU, without downloadable modules. Functions of the desktop that need any of that are greyed (or left out) at the
//! one place that draws or starts them; that place asks [`reason`] and shows it as the tooltip
//! ([`greyed`]) or in the status line. Nothing here changes the desktop: there [`reason`] is always `None`.
//!
//! Menu commands and context menu entries have their own lists in `browser.rs` (`desktop_only`, `hidden`,
//! `hidden_entry`); this table is for the controls inside the panels.

use eframe::egui;

/// A function that may be missing in the browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    /// masks from image analysis (subject, background, sky, people, click selection, depth, person parts): their
    /// models are downloadable modules of the desktop app
    AnalysisMasks,
    /// a new virtual copy: it is an entry of the library
    VirtualCopy,
    /// the HDR rendition (gain map on export, HDR display): not part of the browser version
    HdrOutput,
    /// "Mehr in der Bibliothek" (filmstrip filter): there is no library to switch to
    Library,
}

impl Feature {
    pub const ALL: [Feature; 4] = [Feature::AnalysisMasks, Feature::VirtualCopy, Feature::HdrOutput, Feature::Library];

    /// The reason in the browser (German, the translation key); `None`: works in the browser too.
    const fn browser_reason(self) -> Option<&'static str> {
        match self {
            Feature::AnalysisMasks => Some("Im Browser nicht verfügbar: Masken aus der Bildanalyse brauchen Module der Desktop-App"),
            Feature::VirtualCopy => Some("Im Browser nicht verfügbar: virtuelle Kopien brauchen die Bibliothek der Desktop-App"),
            Feature::HdrOutput => Some("Im Browser nicht verfügbar: die HDR-Fassung gibt es nur in der Desktop-App"),
            Feature::Library => Some("Im Browser nicht verfügbar: die Bibliothek gibt es nur in der Desktop-App"),
        }
    }
}

/// Why `f` is not available here (translated), `None`: it is. Always `None` on the desktop.
pub fn reason(f: Feature) -> Option<String> {
    if !crate::browser::ACTIVE {
        return None;
    }
    f.browser_reason().map(|r| crate::tr(r).to_string())
}

/// The untranslated reason (for callers that translate when drawing, e.g. tile tooltips).
pub fn reason_key(f: Feature) -> Option<&'static str> {
    if crate::browser::ACTIVE {
        f.browser_reason()
    } else {
        None
    }
}

/// Is `f` available here?
pub fn available(f: Feature) -> bool {
    reason(f).is_none()
}

/// Draws `add` greyed when `f` is not available and puts the reason in a tooltip over it (a disabled widget reports
/// no hover itself). Returns what `add` returned; a greyed button never reports a click.
pub fn greyed<R>(ui: &mut egui::Ui, f: Feature, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let why = reason(f);
    let inner = ui.add_enabled_ui(why.is_none(), add);
    if let Some(why) = why {
        let probe = ui.interact(inner.response.rect, inner.response.id.with("web-limit"), egui::Sense::hover());
        crate::lr::hover_tip(ui, &probe, &why);
    }
    inner.inner
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The desktop is unchanged: every function is available, no control is greyed.
    #[test]
    fn desktop_has_everything() {
        assert!(!crate::browser::ACTIVE);
        assert!(Feature::ALL.iter().all(|&f| available(f) && reason_key(f).is_none()));
    }

    /// Every browser reason starts with the common words (users recognise the lock) and has its translations.
    #[test]
    fn reasons_are_uniform() {
        for f in Feature::ALL {
            let r = f.browser_reason().expect("every listed feature is missing in the browser");
            assert!(r.starts_with(crate::browser::UNAVAILABLE), "{f:?}: {r}");
        }
    }
}
