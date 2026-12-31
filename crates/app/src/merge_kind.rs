//! What a merged photo is made for – an exposure bracket (HDR) or a focus stack – and what the two say differently.
//! Everything around a merge (library, jobs, cancelling, ⌘Z, preview, tool) is shared (`hdr_ui.rs`, `library_hdr.rs`,
//! `hdr_live.rs`); the recipe and its panel are not.

use engine::text::Text;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    #[default]
    Hdr,
    Focus,
}

impl Kind {
    pub fn of(src: &rawdev::merged::MergedSource) -> Kind {
        if src.focus.is_some() {
            Kind::Focus
        } else {
            Kind::Hdr
        }
    }

    /// By the name of the merged photo (the library names them).
    pub fn of_name(name: &str) -> Kind {
        if library::merge::kind_of_name(name) == library::merge::FOCUS {
            Kind::Focus
        } else {
            Kind::Hdr
        }
    }

    /// `merge.kind` in the library.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Hdr => library::merge::HDR,
            Kind::Focus => library::merge::FOCUS,
        }
    }

    pub fn from_key(key: &str) -> Option<Kind> {
        [Kind::Hdr, Kind::Focus].into_iter().find(|k| k.key() == key)
    }

    /// Mark on the picture in the grid and the filmstrip.
    pub fn mark(self) -> &'static str {
        match self {
            Kind::Hdr => "HDR",
            Kind::Focus => crate::tr("FOKUS"),
        }
    }

    /// Short name in lines of progress.
    pub fn short(self) -> &'static str {
        match self {
            Kind::Hdr => "HDR",
            Kind::Focus => crate::tr("Fokus"),
        }
    }

    /// Full name of such a photo.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Hdr => "HDR",
            Kind::Focus => crate::tr("Fokus-Stapel"),
        }
    }

    /// Entry of the photo menu: look into it.
    pub fn open(self) -> &'static str {
        match self {
            Kind::Hdr => crate::tr("HDR öffnen"),
            Kind::Focus => crate::tr("Fokus-Stapel öffnen"),
        }
    }

    pub fn remove_only(self) -> &'static str {
        match self {
            Kind::Hdr => crate::tr("HDR entfernen (Quellen bleiben)"),
            Kind::Focus => crate::tr("Fokus-Stapel entfernen (Quellen bleiben)"),
        }
    }

    /// Why the file commands skip it.
    pub fn no_file(self) -> &'static str {
        match self {
            Kind::Hdr => crate::tr("HDR ohne eigene Datei – mit „HDR entfernen (Quellen bleiben)“ aus der Bibliothek nehmen"),
            Kind::Focus => crate::tr("Fokus-Stapel ohne eigene Datei – mit „Fokus-Stapel entfernen (Quellen bleiben)“ aus der Bibliothek nehmen"),
        }
    }

    /// The command (dialogs, undo).
    pub fn command(self) -> &'static str {
        match self {
            Kind::Hdr => crate::tr("HDR zusammenfügen"),
            Kind::Focus => crate::tr("Fokus-Stapel zusammenfügen"),
        }
    }

    pub fn created(self) -> &'static str {
        match self {
            Kind::Hdr => crate::tr("HDR erstellt"),
            Kind::Focus => crate::tr("Fokus-Stapel erstellt"),
        }
    }

    pub fn done(self, seconds: u32) -> Text {
        match self {
            Kind::Hdr => engine::text!("HDR fertig · {s} s", s = seconds),
            Kind::Focus => engine::text!("Fokus-Stapel fertig · {s} s", s = seconds),
        }
    }

    pub fn cancelled(self) -> &'static str {
        match self {
            Kind::Hdr => crate::tr("HDR abgebrochen"),
            Kind::Focus => crate::tr("Fokus-Stapel abgebrochen"),
        }
    }

    /// A new merge cancelled before it showed anything.
    pub fn cancelled_and_gone(self) -> &'static str {
        match self {
            Kind::Hdr => "HDR abgebrochen und entfernt (Quellen bleiben)",
            Kind::Focus => "Fokus-Stapel abgebrochen und entfernt (Quellen bleiben)",
        }
    }

    pub fn not_possible(self) -> &'static str {
        match self {
            Kind::Hdr => crate::tr("HDR nicht möglich"),
            Kind::Focus => crate::tr("Fokus-Stapel nicht möglich"),
        }
    }

    pub fn failed(self, why: &str) -> String {
        match self {
            Kind::Hdr => crate::trf!("HDR nicht möglich: {e}", e = why),
            Kind::Focus => crate::trf!("Fokus-Stapel nicht möglich: {e}", e = why),
        }
    }

    pub fn not_created(self, why: &str) -> String {
        match self {
            Kind::Hdr => crate::trf!("HDR nicht angelegt: {e}", e = why),
            Kind::Focus => crate::trf!("Fokus-Stapel nicht angelegt: {e}", e = why),
        }
    }

    pub fn not_changed(self, why: &str) -> String {
        match self {
            Kind::Hdr => crate::trf!("HDR nicht geändert: {e}", e = why),
            Kind::Focus => crate::trf!("Fokus-Stapel nicht geändert: {e}", e = why),
        }
    }

    pub fn remove(self) -> &'static str {
        match self {
            Kind::Hdr => crate::tr("HDR entfernen"),
            Kind::Focus => crate::tr("Fokus-Stapel entfernen"),
        }
    }

    pub fn not_removed(self, why: &str) -> String {
        match self {
            Kind::Hdr => crate::trf!("HDR nicht entfernt: {e}", e = why),
            Kind::Focus => crate::trf!("Fokus-Stapel nicht entfernt: {e}", e = why),
        }
    }

    /// Waiting for the drive of `n` frames since `s` seconds.
    pub fn checking(self, n: usize, s: u64) -> String {
        let k = self.short();
        if s >= 1 {
            crate::trf!("{k}: prüfe, ob die {n} Aufnahmen erreichbar sind … {s} s", k = k, n = n, s = s)
        } else {
            crate::trf!("{k}: prüfe, ob die {n} Aufnahmen erreichbar sind …", k = k, n = n)
        }
    }
}

/// How the frames are merged.
#[derive(Clone, Debug, PartialEq)]
pub enum Recipe {
    Hdr(hdr::Settings),
    Focus(focus::Settings),
}

impl Recipe {
    pub fn kind(&self) -> Kind {
        match self {
            Recipe::Hdr(_) => Kind::Hdr,
            Recipe::Focus(_) => Kind::Focus,
        }
    }

    pub fn algo(&self) -> u32 {
        match self {
            Recipe::Hdr(_) => hdr::ALGO_VERSION,
            Recipe::Focus(_) => focus::ALGO_VERSION,
        }
    }

    pub fn json(&self) -> String {
        match self {
            Recipe::Hdr(s) => serde_json::to_string(s),
            Recipe::Focus(s) => serde_json::to_string(s),
        }
        .unwrap_or_default()
    }

    /// Settings whose result a change of the painted areas or corrections starts from: its own cache entry.
    pub fn base_json(&self) -> Option<String> {
        match self {
            Recipe::Hdr(s) => serde_json::to_string(&s.base()).ok(),
            Recipe::Focus(s) => (!s.corrections.is_empty()).then(|| serde_json::to_string(&s.base()).ok()).flatten(),
        }
    }

    pub fn source(&self, file: i64, paths: Vec<PathBuf>, key: String, base_key: String) -> rawdev::merged::MergedSource {
        match self {
            Recipe::Hdr(s) => rawdev::merged::MergedSource::new(file, paths, s.clone(), key, base_key),
            Recipe::Focus(s) => rawdev::merged::MergedSource::new_focus(file, paths, s.clone(), key, base_key),
        }
    }
}
