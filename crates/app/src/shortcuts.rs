//! Central table of all keyboard shortcuts: source for the overview (⌘K), the Mac menu (shortcuts
//! and titles) and new queries ([`pressed`]). A test checks that no key is bound twice in
//! overlapping contexts.
//!
//! Rules: existing single keys stay unchanged; new
//! overlays of the sensor view only with ⌥ + letter. A letter is the letter printed on the key, whatever the
//! layout; with ⌥ the system reports only the place of the key ("ç" instead of C), the letter then comes from the
//! layout learned while typing ([`layout`]).

use eframe::egui;
use egui::Key;
use crate::menu::i18n::{self,Text};

/// Where a shortcut applies. `SingleImage` includes the sensor view (it is a view of it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    Everywhere,
    Raster,
    SingleImage,
    Sensor,
    /// the photo comparison (photo_compare_ui.rs) in the library and in Develop: own keys while it is open, before
    /// those of the grid and the single image (it takes the key events it handles)
    Compare,
    /// the module Print (print_room.rs): its own keys; of the others only the module keys act there
    PrintRoom,
    /// looking into a merged photo (merge_area.rs): it takes these keys before the list and the single image
    MergeArea,
    /// the slideshow (slideshow.rs): it takes the whole window and all keys
    Slideshow,
    /// the import window (import_grid.rs): a modal window, only its own keys act
    ImportWindow,
}

impl Context {
    pub fn title(self) -> &'static str {
        match self {
            Context::Everywhere => i18n::text(Text::Everywhere),
            Context::Raster => i18n::text(Text::Grid),
            Context::SingleImage => i18n::text(Text::SinglePhoto),
            Context::Sensor => i18n::text(Text::SensorView),
            Context::Compare => crate::tr("Vergleich"),
            Context::PrintRoom => crate::tr("Drucken"),
            Context::MergeArea => crate::tr("Zusammenfügen"),
            Context::Slideshow => crate::tr("Diashow"),
            Context::ImportWindow => crate::tr("Import"),
        }
    }

    /// Can both apply at the same time?
    pub fn overlaps(self, o: Context) -> bool {
        use Context::*;
        match (self, o) {
            // while Print is open only its keys and the module keys act (main.rs: `dialog_open`, print_room.rs)
            (PrintRoom, PrintRoom) => true,
            (PrintRoom, _) | (_, PrintRoom) => false,
            (ImportWindow, ImportWindow) => true,
            (ImportWindow, _) | (_, ImportWindow) => false,
            (Slideshow, Slideshow) => true,
            (Slideshow, _) | (_, Slideshow) => false,
            (MergeArea, MergeArea) => true,
            (MergeArea, _) | (_, MergeArea) => false,
            (Everywhere, _) | (_, Everywhere) => true,
            (a, b) if a == b => true,
            (SingleImage, Sensor) | (Sensor, SingleImage) => true,
            _ => false,
        }
    }
}

/// Modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Mods {
    pub cmd: bool,
    pub shift: bool,
    pub alt: bool,
}

const N: Mods = Mods { cmd: false, shift: false, alt: false };
const C: Mods = Mods { cmd: true, shift: false, alt: false };
const CS: Mods = Mods { cmd: true, shift: true, alt: false };
const CA: Mods = Mods { cmd: true, shift: false, alt: true };
const CSA: Mods = Mods { cmd: true, shift: true, alt: true };
const S: Mods = Mods { cmd: false, shift: true, alt: false };
const A: Mods = Mods { cmd: false, shift: false, alt: true };
const SA: Mods = Mods { cmd: false, shift: true, alt: true };

/// Trigger: a key (with modifiers) or a mouse gesture (overview only).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    KeyPress(Mods, Key),
    /// several keys with the same effect (e.g. stars 1…5) – as text for the overview
    Shortcuts(Mods, &'static [Key]),
    Geste(&'static str),
}

pub struct Shortcut {
    pub id: &'static str,
    pub context: Context,
    pub trigger: Trigger,
    pub effect: &'static str,
}

const fn t(id: &'static str, context: Context, m: Mods, k: Key, effect: &'static str) -> Shortcut {
    Shortcut { id, context, trigger: Trigger::KeyPress(m, k), effect }
}
const fn ts(id: &'static str, context: Context, m: Mods, k: &'static [Key], effect: &'static str) -> Shortcut {
    Shortcut { id, context, trigger: Trigger::Shortcuts(m, k), effect }
}
const fn g(id: &'static str, context: Context, text: &'static str, effect: &'static str) -> Shortcut {
    Shortcut { id, context, trigger: Trigger::Geste(text), effect }
}

use Context::{SingleImage as E, Raster as R, Sensor as SE, Everywhere as U, Compare as CM, PrintRoom as PR, Slideshow as SL, ImportWindow as IM};

/// Hold to show "before" (compare_view.rs `Peek`).
pub const PEEK: &str = "peek_before";

/// Opens the "Retouch" tool of the rail.
pub const RETOUCH: &str = "tool_retouch";

/// All shortcuts.
pub const ALL: &[Shortcut] = &[
    // everywhere
    t("tab_info", U, C, Key::I, "Werkzeug „Info“ öffnen"),
    t("tab_info_grid", R, N, Key::I, "Werkzeug „Info“ öffnen"),
    t("tab_edit", U, N, Key::E, "Werkzeug „Bearbeiten“ öffnen"),
    t("export", U, CS, Key::E, "Exportieren (Dialog)"),
    t("export_last", U, CSA, Key::E, "Mit letzten Einstellungen exportieren (ohne Fenster)"),
    t("print", U, C, Key::P, "Drucken (Modul Drucken)"),
    // the comparison keeps ⌘↩ for itself while it is open (it takes its keys first)
    t("slideshow", U, C, Key::Enter, "Diashow: Auswahl, sonst alle Fotos der Ansicht"),
    t("merge_hdr", U, CS, Key::H, "HDR zusammenfügen (Dialog)"),
    t("import", U, CS, Key::I, "Importieren (Speicherkarte oder Ordner)"),
    t("open_folder", U, C, Key::O, "Ordner ansehen, ohne zu importieren"),
    // ⌘R turns the photo: ⌥⌘R (Ctrl+Alt+R on Windows) reads a viewed folder again
    t("refresh_folder", U, CA, Key::R, "angesehenen Ordner neu einlesen"),
    t("settings", U, C, Key::Comma, "Einstellungen"),
    // the activity list (the Activity fach, activity.rs); also Window → Activities
    t("activities", U, CA, Key::A, "Aktivitäten zeigen (laufende Arbeit, Fehler, Importe)"),
    // only while the settings are open (modal window); takes ⌘F before the library's search field
    t("prefs_search", U, C, Key::F, "Einstellungen durchsuchen"),
    t("overview", U, C, Key::K, "diese Übersicht"),
    // photo zoom in Develop and in the comparison (main.rs `zoom_shortcuts`); in the darkroom ⌘+ / ⌘− stay with the grain loupe
    t("image_zoom_in", U, C, Key::Plus, "Foto vergrößern (im Filmlabor: Körnungs-Lupe)"),
    t("image_zoom_in_us", U, C, Key::Equals, "Foto vergrößern (US-Tastatur)"),
    t("image_zoom_out", U, C, Key::Minus, "Foto verkleinern (im Filmlabor: Körnungs-Lupe)"),
    t("image_zoom_fit", U, C, Key::Num0, "Foto einpassen"),
    // UI size in steps 90 … 200 % (prefs.rs). With ⇧ the keys arrive differently per layout (German ⇧+ = *, ⇧- = _,
    // ⇧0 = =): without a logical key egui reports the physical one, so the German positions are listed as well
    t("ui_larger", U, CS, Key::Plus, "Oberfläche vergrößern"),
    t("ui_larger_us", U, CS, Key::Equals, "Oberfläche vergrößern (US-Tastatur)"),
    t("ui_larger_de", U, CS, Key::CloseBracket, "Oberfläche vergrößern (deutsche Tastatur)"),
    t("ui_smaller", U, CS, Key::Minus, "Oberfläche verkleinern"),
    t("ui_smaller_de", U, CS, Key::Slash, "Oberfläche verkleinern (deutsche Tastatur)"),
    t("ui_reset", U, CS, Key::Num0, "Oberfläche auf 100 %"),
    t("show_in_finder", U, CS, Key::F, "Im Finder zeigen"),
    t("show_in_library_folder", U, CA, Key::F, "Im Ordner der Bibliothek anzeigen"),
    t("side_panels", U, N, Key::Tab, "Seitenleisten ein/aus"),
    t("all_panels", U, S, Key::Tab, "alle Bedienfelder ein/aus"),
    ts("stars", U, N, &[Key::Num0, Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5], "Sterne löschen / setzen (⇧: danach nächstes Foto)"),
    ts("label", U, N, &[Key::Num6, Key::Num7, Key::Num8, Key::Num9], "Farbetikett Rot / Gelb / Grün / Blau"),
    t("pick", U, N, Key::P, "Als Auswahl markieren"),
    t("reject", U, N, Key::X, "Als abgelehnt markieren"),
    t("unflag", U, N, Key::U, "Markierung aufheben"),
    // auto_advance.rs: after P/X to the next undecided photo, after stars and labels to the next one
    t("auto_advance", U, CA, Key::P, "Nach Markieren weiter ein/aus"),
    t("quick", U, N, Key::B, "zur Schnellsammlung hinzufügen / daraus entfernen"),
    t("quick_show", U, C, Key::B, "Schnellsammlung zeigen"),
    t("quick_save", U, CA, Key::B, "Schnellsammlung als Sammlung sichern …"),
    t("quick_clear", U, CS, Key::B, "Schnellsammlung leeren …"),
    t("arrange_keywords", R, CS, Key::K, "Stichwörter ordnen … (Bibliothek)"),
    t("undo", U, C, Key::Z, "Rückgängig"),
    t("redo", U, CS, Key::Z, "Wiederholen"),
    t("copy_photo", U, C, Key::C, "Foto kopieren (Zwischenablage, z. B. zum Einfügen in eine Mail; in Textfeldern: Text kopieren)"),
    t("copy_settings", U, CS, Key::C, "Entwicklungseinstellungen kopieren"),
    t("copy_settings_all", E, CSA, Key::C, "Alle Entwicklungseinstellungen kopieren (ohne Dialog)"),
    t("paste_settings", U, CS, Key::V, "Entwicklungseinstellungen einfügen (auf alle ausgewählten Fotos)"),
    t("copy_metadata", U, CA, Key::C, "Metadaten kopieren (Stichwörter, Texte, Ort, Bewertung …; Auswahl im Dialog)"),
    t("paste_metadata", U, CA, Key::V, "Metadaten einfügen (auf alle ausgewählten Fotos)"),
    t("sync_settings", U, CSA, Key::V, "Einstellungen vom Haupt-Foto auf die Auswahl übertragen"),
    t("auto_sync", U, CSA, Key::A, "Automatisch übertragen ein/aus (mehrere Fotos ausgewählt)"),
    t("reset_all", U, CSA, Key::R, "Alle Einstellungen zurücksetzen (⌘Z nimmt es zurück)"),
    t("auto_tone", U, C, Key::U, "Automatisch: Tonwerte aus dem Bild"),
    t("virtual_copy", U, CS, Key::D, "virtuelle Kopie anlegen"),
    t("new_collection", U, C, Key::N, "Neue Sammlung …"),
    t("second_window", U, CS, Key::N, "Zweites Fenster ein/aus"),
    t("second_window_hold", U, CS, Key::Enter, "Aktives Foto im zweiten Fenster festhalten / lösen"),
    t("quit", U, C, Key::Q, "graineo beenden (sichert die Einstellungen des Fotos)"),
    t("trash_rejected", U, CA, Key::Backspace, "abgelehnte Fotos in den Papierkorb"),
    t("trash_selected", U, C, Key::Backspace, "ausgewählte Fotos in den Papierkorb (mit Rückfrage), auch in einer Sammlung"),
    ts("delete_selected", U, N, &[Key::Backspace, Key::Delete], "ausgewählte Fotos löschen (Papierkorb, mit Rückfrage); in einer Sammlung nur aus der Sammlung entfernen, die Datei bleibt"),
    // Grid
    t("single_photo", R, N, Key::Enter, "Einzelbild öffnen (auch Leertaste, D, Doppelklick); auf einer zugeklappten Serie: aufklappen"),
    t("single_photo_space", R, N, Key::Space, "Einzelbild öffnen"),
    t("single_photo_d", R, N, Key::D, "Einzelbild öffnen"),
    t("select_all", R, C, Key::A, "alle auswählen"),
    t("select_none", R, C, Key::D, "Auswahl aufheben"),
    t("search", R, C, Key::F, "Suchfeld der Bibliothek"),
    t("filter_row", R, S, Key::F, "Filterzeile der Bibliothek auf-/zuklappen"),
    t("grid_smaller", R, N, Key::Minus, "Vorschauen im Raster kleiner"),
    t("grid_larger", R, N, Key::Plus, "Vorschauen im Raster größer"),
    t("grid_larger_us", R, N, Key::Equals, "Vorschauen im Raster größer (US-Tastatur)"),
    // grid_switches.rs: the two switches of the bottom bar's "Raster" menu
    t("grid_jump_bar", R, A, Key::J, "Sprungleiste ein/aus"),
    t("grid_group_heads", R, A, Key::H, "Gruppenüberschriften ein/aus"),
    t("jump_to_selection", R, N, Key::C, "zur Auswahl springen (aktives Foto in die Mitte des Rasters)"),
    g("grid_arrows", R, "← → ↑ ↓", "aktives Foto wechseln"),
    // page_nav.rs: ⇧ extends the selection; on a Mac keyboard without these keys: fn with the arrows
    g("grid_home_end", R, "Pos1 / Ende", "erstes / letztes Foto (⇧: Auswahl erweitern)"),
    g("grid_page", R, "Bild↑ / Bild↓", "eine Seite zurück / vor (⇧: Auswahl erweitern)"),
    t("move_collection_up", R, CA, Key::ArrowUp, "gezeigte Sammlung in ihrer Ebene nach oben"),
    t("move_collection_down", R, CA, Key::ArrowDown, "gezeigte Sammlung in ihrer Ebene nach unten"),
    t("order_earlier", R, C, Key::ArrowLeft, "Eigene Reihenfolge einer Sammlung oder Serie: gewählte Fotos eine Stelle nach vorn"),
    t("order_later", R, C, Key::ArrowRight, "Eigene Reihenfolge einer Sammlung oder Serie: gewählte Fotos eine Stelle nach hinten"),
    t("order_first", R, CS, Key::ArrowLeft, "Eigene Reihenfolge einer Sammlung oder Serie: gewählte Fotos an den Anfang"),
    t("order_last", R, CS, Key::ArrowRight, "Eigene Reihenfolge einer Sammlung oder Serie: gewählte Fotos ans Ende"),
    t("order_row_up", R, C, Key::ArrowUp, "Eigene Reihenfolge einer Sammlung oder Serie: gewählte Fotos eine Zeile nach oben"),
    t("order_row_down", R, C, Key::ArrowDown, "Eigene Reihenfolge einer Sammlung oder Serie: gewählte Fotos eine Zeile nach unten"),
    t("order_lift", R, C, Key::X, "Eigene Reihenfolge einer Sammlung: gewählte Fotos aufnehmen"),
    t("order_drop", R, C, Key::V, "Eigene Reihenfolge einer Sammlung: aufgenommene Fotos vor dem aktiven Foto ablegen"),
    g("grid_click", R, "⌘-/⇧-Klick", "Auswahl erweitern / Bereich"),
    g("grid_marquee", R, "⇧-Ziehen", "Aufziehrahmen von überall (auch auf einem Foto): Fotos zur Auswahl hinzufügen"),
    g("people_yes", R, "↩", "Personen: Ja – Vorschlag annehmen bzw. Stapel öffnen"),
    g("people_no", R, "⌫", "Personen: Nein – Vorschlag ablehnen bzw. Name entfernen"),
    g("people_name", R, "N", "Personen: anderen Namen eintragen, Gruppe benennen, Person umbenennen"),
    g("people_photo", R, "D", "Personen: Foto des gewählten Gesichts in Entwickeln öffnen (auch Doppelklick aufs große Foto; zurück mit Esc)"),
    g("people_large", R, "Leertaste", "Personen: Foto groß zeigen und zurück zum Raster (auch Doppelklick auf ein Gesicht; Esc schließt)"),
    t("people_frames", R, N, Key::H, "Personen: Gesichtsrahmen im großen Foto ein/aus"),
    g("people_back", R, "Esc", "Personen: zurück aus einem geöffneten Stapel bzw. aus dem großen Foto"),
    t("rename", R, N, Key::F2, "ausgewählte Fotos umbenennen"),
    t("stack_toggle", R, N, Key::S, "Serie/Stapel des aktiven Fotos auf-/zuklappen"),
    ts("stack_step", R, A, &[Key::ArrowLeft, Key::ArrowRight], "durch die Fotos der Serien gehen: eine zugeklappte Serie öffnet sich und schließt sich wieder, wenn man sie verlässt"),
    t("stack_toggle_all", U, S, Key::S, "alle Serien und Stapel auf-/zuklappen"),
    t("stack_group", R, C, Key::G, "Auswahl zu einem Stapel bündeln (Titelfoto = aktives Foto)"),
    t("stack_dissolve", R, CS, Key::G, "Serie/Stapel auflösen (die Fotos werden nie wieder zusammengelegt)"),
    t("stack_cover", R, A, Key::T, "aktives Foto als Titelfoto seiner Serie / seines Stapels"),
    // RAW+JPEG pairs (library_pair_view.rs); ⌥R of the sensor view acts only in the single image
    t("pair_switch", R, A, Key::R, "RAW+JPEG: andere Fassung zeigen (Auswahl: alle Paare)"),
    t("stack_review", R, N, Key::N, "Vergleichen: die ausgewählten Fotos bzw. die ganze Serie des aktiven Fotos"),
    t("stack_pick", R, A, Key::P, "ganze Serie als Auswahl markieren"),
    t("stack_reject", R, A, Key::X, "ganze Serie ablehnen"),
    t("stack_unflag", R, A, Key::U, "Markierung der ganzen Serie aufheben"),
    ts("stack_stars", R, A, &[Key::Num0, Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5], "Sterne der ganzen Serie löschen / setzen"),
    ts("stack_label", R, A, &[Key::Num6, Key::Num7, Key::Num8, Key::Num9], "Farbetikett der ganzen Serie"),
    g("pairs_switch", R, "← →", "RAW+JPEG doppelt prüfen: voriges / nächstes Paar"),
    g("pairs_check", R, "Leertaste", "RAW+JPEG doppelt prüfen: JPEG anhaken / abhaken"),
    g("pairs_list", R, "Esc", "RAW+JPEG doppelt prüfen: zurück zur Liste"),
    // Photo comparison (photo_compare_ui.rs): in the library and in Develop, before the keys of grid and single image
    t("cmp_mode_compare", CM, N, Key::V, "Modus Vergleich (Felder nebeneinander)"),
    t("cmp_mode_tournament", CM, S, Key::T, "Modus Turnier (Duelle bis Platz 1–3)"),
    t("cmp_arrange", CM, N, Key::G, "Anordnung weiterschalten: Auto · 1 Reihe · 1 Spalte · 2 × 2 · Gewähltes groß · Alle"),
    t("cmp_zoom", CM, N, Key::Z, "Zoom umschalten: Einpassen ↔ zuletzt benutzte Stufe (an Fokuspunkt, Gesicht oder schärfster Stelle)"),
    t("cmp_zoom_200", CM, S, Key::Z, "200 %"),
    g("cmp_space", CM, "Leertaste halten", "100 % an der Maus, solange gehalten"),
    t("cmp_coupled", CM, N, Key::L, "Zoom und Verschieben gekoppelt an/aus"),
    g("cmp_single", CM, "⇧-Ziehen", "ein Feld einzeln verschieben"),
    t("cmp_align", CM, N, Key::A, "Ausrichten: Einzel-Versätze zurücksetzen"),
    t("cmp_fit", CM, S, Key::G, "Füllen ↔ ganz zeigen: Fotos füllen ihr Feld oder stehen ganz darin"),
    t("cmp_focus_point", CM, S, Key::F, "Fokuspunkt der Kamera in allen Feldern"),
    t("cmp_sharp_spot", CM, S, Key::K, "Messstelle des Schärfewerts in allen Feldern"),
    t("cmp_peaking", CM, N, Key::K, "Kanten zeigen (Fokus-Peaking, gleiche Schwelle in allen Feldern)"),
    t("cmp_clipping", CM, N, Key::J, "Clipping in allen Feldern"),
    t("cmp_exif", CM, N, Key::I, "Aufnahme-Zeile (Abweichungen hervorgehoben)"),
    t("cmp_measure", CM, N, Key::M, "Messen: Rechteck ziehen, Schärfewert je Feld"),
    t("cmp_faces", CM, N, Key::H, "Gesichterleiste ein/aus"),
    t("cmp_reference", CM, N, Key::R, "fokussiertes Foto als Referenz festhalten / aufheben"),
    t("cmp_blink", CM, N, Key::W, "Blinken: Referenz und Kandidat abwechselnd (nochmal: nebeneinander)"),
    t("cmp_wipe", CM, S, Key::W, "Wischer zwischen Referenz und Kandidat (nochmal: nebeneinander)"),
    t("cmp_difference", CM, A, Key::W, "Differenzbild zwischen Referenz und Kandidat (nochmal: nebeneinander)"),
    ts("cmp_field", CM, A, &[Key::Num1, Key::Num2, Key::Num3, Key::Num4], "Feld 1–4 fokussieren"),
    g("cmp_arrows", CM, "← →", "fokussiertes Feld bzw. Kandidat wechseln; im Turnier: linkes / rechtes Foto behalten"),
    t("cmp_tie", CM, N, Key::Equals, "Turnier: gleich gut (beide bleiben)"),
    t("cmp_both_out", CM, N, Key::Minus, "Turnier: beide raus"),
    g("cmp_last_duel", CM, "⌘Z", "Turnier: letztes Duell zurücknehmen"),
    t("cmp_choose", CM, N, Key::Enter, "fokussiertes Foto als bestes wählen (Titelfoto + Markierung „Auswahl“)"),
    t("cmp_rest", CM, S, Key::X, "Rest ablehnen: alle Fotos außer den markierten (ein ⌘Z)"),
    t("cmp_develop", CM, N, Key::D, "fokussiertes Foto in Entwickeln öffnen"),
    t("cmp_finish", CM, C, Key::Enter, "Serie als gesichtet abschließen (der Vorschlag wird Titelfoto, wenn du keins gewählt hast), weiter zur nächsten ungesichteten"),
    t("cmp_back", CM, N, Key::Escape, "Vergleich beenden (im Turnier: anhalten)"),
    // Single image
    t("grid", E, N, Key::G, "zurück ins Raster (auch Esc)"),
    t("compare_open", E, N, Key::N, "Vergleichen: die im Filmstreifen ausgewählten Fotos"),
    t("grid_esc", E, N, Key::Escape, "zurück ins Raster (wenn kein Werkzeug offen ist)"),
    t("tab_edit_d", E, N, Key::D, "Werkzeug „Bearbeiten“ öffnen"),
    t("info_overlay", E, N, Key::I, "Infoleiste im Foto: 1 Zeile → 2 Zeilen → 4 Zeilen → aus"),
    t("pin_histogram", U, S, Key::H, "Histogramm oben festhalten (Bearbeiten, Masken) ein/aus"),
    t("spinner_info", U, A, Key::I, "Rechenanzeige: immer ↔ nur bei längerem Warten (Kreisel und Rechenschritt, auch ⌃⌥I)"),
    g("arrows", E, "← / →", "vorheriges / nächstes Foto"),
    g("strip_home_end", E, "Pos1 / Ende", "erstes / letztes Foto des Filmstreifens (⇧: Auswahl erweitern)"),
    g("strip_page", E, "Bild↑ / Bild↓", "eine Filmstreifenbreite zurück / vor (⇧: Auswahl erweitern)"),
    ts("stack_step_single", E, A, &[Key::ArrowLeft, Key::ArrowRight], "vorheriges / nächstes Foto, auch in zugeklappte Serien hinein (sie schließen sich wieder, wenn man sie verlässt)"),
    t("stack_toggle_single", E, N, Key::S, "Serie/Stapel des aktiven Fotos auf-/zuklappen (Filmstreifen)"),
    t("stack_open_enter", E, N, Key::Enter, "zugeklappte Serie im Filmstreifen aufklappen (wie Doppelklick)"),
    t("zoom", E, N, Key::Z, "Zoom umschalten: Einpassen ↔ zuletzt benutzte Stufe (auch Leertaste)"),
    t("zoom_space", E, N, Key::Space, "Zoom umschalten"),
    t("before", E, S, Key::V, "Vorher ↔ Nachher: Standardentwicklung ↔ Aktuell (linke Seite wählbar)"),
    // held, not toggled (compare_view.rs `Peek`); the physical key left of 1 (left hand): "^" on German, "`" on US
    // keyboards, matched by its physical position whatever the layout (on a German Mac also the "<" key: macOS reports
    // both as the same physical key)
    t(PEEK, E, N, Key::Backtick, "Gedrückt halten: Vorher zeigen (gewählte linke Seite, Entwickeln)"),
    t("overlays", E, N, Key::H, "Retusche-Punkte und Maskenkonturen ein/aus (in den Werkzeugen „Masken“ und „Retusche“ sichtbar)"),
    t("tool_retouch", E, N, Key::Q, "rechte Leiste: Werkzeug „Retusche“"),
    t("mask_overlay", E, S, Key::O, "Überlagerung der Maske: Automatisch → Immer (Darstellungen) → Aus (im Werkzeug „Masken“)"),
    g("mask_delete", E, "⌫ / Entf", "gewählte Maske löschen (im Werkzeug „Masken“, statt des Fotos)"),
    t("brush_smaller", E, N, Key::Comma, "Pinsel kleiner"),
    t("brush_larger", E, N, Key::Period, "Pinsel größer"),
    t("brush_softer", E, S, Key::Comma, "Pinsel weicher"),
    t("brush_harder", E, S, Key::Period, "Pinsel härter"),
    g("brush_wheel_size", E, "⇧ + Mausrad über dem Foto", "Pinselgröße (alle Pinsel; Trackpad stufenlos)"),
    g("brush_wheel_hardness", E, if cfg!(target_os = "macos") { "⌃⇧ / ⌘⇧ + Mausrad über dem Foto" } else { "Strg+⇧ + Mausrad über dem Foto" }, "Pinselhärte (Masken, Abwedeln/Nachbelichten)"),
    g("brush_erase", E, "⌥ beim Malen", "Radiert aus der Maske"),
    g("brush_line", E, "⇧-Klick beim Malen", "Gerade Linie vom letzten Punkt"),
    g("grade_strength", E, "⇧-Ziehen am Farbrad", "Farbtonung: nur die Stärke ändern (Farbton bleibt)"),
    g("grade_hue", E, if cfg!(target_os = "macos") { "⌘-Ziehen am Farbrad" } else { "Strg-Ziehen am Farbrad" }, "Farbtonung: nur den Farbton ändern (Stärke bleibt)"),
    g("mask_esc", E, "Esc", "Werkzeug der Maske beenden (Pinsel, Griffe, Klick-Auswahl)"),
    g("retouch_select", E, "Klick auf einen Kreis", "Retusche-Punkt wählen; Ziehen verschiebt Punkt oder Quelle"),
    g("retouch_delete", E, "⌫ / Entf", "gewählten Retusche-Punkt löschen (statt des Fotos)"),
    g("retouch_esc", E, "Esc", "Retusche-Werkzeug und Auswahl beenden"),
    g("remove_confirm", E, "↩ / Esc", "„Stelle entfernen“: markierte Stelle entfernen / Markierung verwerfen"),
    t("camera_jpeg", E, S, Key::R, "Referenz: Kamera-JPEG"),
    t("black_white", E, N, Key::V, "Farbe ↔ Schwarzweiß"),
    t("focus_frame", E, S, Key::F, "Fokusfeld der Kamera ein/aus (Z/Klick: zoomt an diese Stelle)"),
    t("clipping", E, N, Key::J, "Clipping anzeigen (Sensor-Ansicht: RAW-Clipping)"),
    t("hdr_glow", E, S, Key::J, "HDR: leuchtende Bereiche zeigen (mit HDR-Bildschirm: normal ↔ leuchtend)"),
    t("eyedropper", E, N, Key::W, "Weißabgleich am Bild (Klick: neutral setzen; Mausrad oder Ziehen ändert, ⇧ fein; nochmal W: Temperatur → Tönung → aus)"),
    t("eyedropper_smaller", E, N, Key::Minus, "Weißabgleich-Pipette: kleinere Probe"),
    t("eyedropper_larger", E, N, Key::Plus, "Weißabgleich-Pipette: größere Probe"),
    t("eyedropper_larger_us", E, N, Key::Equals, "Weißabgleich-Pipette: größere Probe (US-Tastatur)"),
    g("eyedropper_shift", E, "⇧-Klick mit der Pipette", "weitere Probe: Weißabgleich aus dem Mittel aller Proben, Pipette bleibt an"),
    t("loupe", E, N, Key::O, "Lupe am Mauszeiger (Scrollen: 100/200/400 %)"),
    // N is taken by "compare_open" (all single letters of the single image are); ⇧N is free
    t("navigator", E, S, Key::N, "Navigator beim Zoomen ein/aus"),
    t("sensor_field", E, N, Key::M, "Messfeld (Foveon: Rauschen/SNR je Schicht)"),
    t("assessment_frame", E, S, Key::B, "Beurteilungsrahmen: Foto auf Mittelgrau mit weißem Rand ein/aus"),
    t("lights_out", U, N, Key::L, "Licht: gedämpft → aus → an (im Vergleich: Kopplung)"),
    // F = the preview in the window, ⌥⇧F = across the whole screen (⇧F is the focus field, the filter row, the comparison)
    t("full_preview", U, N, Key::F, "Vollbild-Vorschau: nur das Foto (nochmal F oder Esc: zurück)"),
    t("full_preview_screen", U, SA, Key::F, "Vollbild-Vorschau über den ganzen Bildschirm (nochmal: Vollbild verlassen)"),
    // the system's own for the window on a Mac: ⌃⌘F
    #[cfg(not(target_os = "macos"))]
    t("window_full_screen", U, N, Key::F11, "Fenster im Vollbild ein/aus (Leisten bleiben)"),
    t("soft_proof", U, C, Key::Y, "Farbproof: Voller Umfang ↔ zuletzt gewählter Farbraum"),
    t("gamut_warning", U, CS, Key::Y, "Farbumfang-Warnung: Pixel außerhalb des Proof-Farbraums markieren"),
    t("crop", E, N, Key::R, "Freistellen & Ausrichten"),
    t("straighten", E, N, Key::A, "Ausrichten: Linie am Horizont ziehen"),
    // while the crop tool is open: ↩ and X belong to it (main.rs `shortcuts`)
    t("crop_apply", E, N, Key::Enter, "Freistellen: anwenden"),
    t("crop_swap", E, N, Key::X, "Freistellen: Hoch- und Querformat tauschen"),
    g("crop_beyond", E, if cfg!(target_os = "macos") { "⌘-Ziehen an einem Griff des Rahmens" } else { "Strg-Ziehen an einem Griff des Rahmens" }, "Freistellen: Rahmen über den Bildrand hinaus ziehen (Fläche außerhalb grau)"),
    t("curve_auto_brightness", E, S, Key::A, "Gradationskurve: Auto (Spreizung)"),
    t("auto_chosen", E, A, Key::A, "Gewählte Automatiken anwenden (wie ein Klick auf AUTO)"),
    t("curve_auto_rgb", E, SA, Key::A, "Gradationskurve: Auto (RGB)"),
    // the "WB" button of the auto row under the histogram (hist_block.rs)
    t("wb_auto", E, CS, Key::U, "Weißabgleich: Automatisch"),
    t("rotate_left", U, C, Key::R, "90° nach links drehen"),
    t("rotate_right", U, CS, Key::R, "90° nach rechts drehen"),
    t("toolbar", E, S, Key::T, "Werkzeugleiste unter dem Bild ein/aus"),
    t("color_adjust", E, N, Key::C, "Farben am Bild einstellen (Farbmischer: Mausrad oder Ziehen ändert den Farbbereich unter dem Zeiger, ⇧ fein; nochmal C: Farbton → Sättigung → Luminanz → aus)"),
    t("tone_eq_adjust", E, N, Key::T, "Tonwerte am Bild einstellen ein/aus (Tonwert-Equalizer: Mausrad oder Ziehen ändert die Zone unter dem Zeiger)"),
    t("compare", E, N, Key::Y, "Standardentwicklung | Aktuell nebeneinander"),
    t("snapshot", E, S, Key::Y, "Schnappschuss anlegen"),
    t("swap_sides", E, A, Key::Y, "Vergleich: linke und rechte Seite tauschen"),
    t("darkroom", E, S, Key::D, "Filmlabor ein/aus (dort: Tab nur Bild)"),
    t("dk_zoom_plus", E, C, Key::Plus, "Filmlabor: nächste Körnungs-Lupenstufe"),
    t("dk_zoom_equals", E, C, Key::Equals, "Filmlabor: nächste Körnungs-Lupenstufe (US-Tastatur)"),
    t("dk_zoom_minus", E, C, Key::Minus, "Filmlabor: vorherige Körnungs-Lupenstufe"),
    t("dk_contact", E, N, Key::K, "Papiervergleich des Filmlabors ein/aus (Esc schließt zuerst)"),
    t("f6", U, N, Key::F6, "Filmstreifen ein/aus"),
    // the switch in the filmstrip header (strip_marks.rs); also in the library and the print room
    t("strip_info", U, CA, Key::I, "Infos im Filmstreifen ein/aus (Markierung, Sterne, Schnellsammlung auf den Miniaturen)"),
    t("f7", U, N, Key::F7, "linke Leiste ein/aus"),
    t("f8", U, N, Key::F8, "rechte Leiste ein/aus"),
    g("single_click", E, "Einfachklick ins Bild", "Einpassen ↔ zuletzt benutzte Zoomstufe an dieser Stelle (ohne aktives Werkzeug)"),
    g("double_click", E, "Doppelklick ins Bild", "zurück zur Bibliothek (ohne aktives Werkzeug)"),
    g("trackpad", E, "Zwei Finger wischen / Mausrad", "vergrößertes Bild verschieben"),
    g("zoom_gesture", E, "Zusammenziehen / ⌘ oder ⌥ + Scrollen", "zoomen"),
    // Sensor view (overlays, ⌥ + physical key)
    t("sensor_clipping", SE, A, Key::C, "Overlay RAW-Clipping"),
    t("sensor_reserve", SE, A, Key::R, "Overlay JPEG-Reserve"),
    t("sensor_sharpness", SE, A, Key::F, "Overlay Schärfe / Fokus-Peaking"),
    t("sensor_moire", SE, A, Key::M, "Overlay Moiré / Falschfarben"),
    t("sensor_noise", SE, A, Key::N, "Overlay Rauschen"),
    t("sensor_defects", SE, A, Key::D, "Overlay Defektpixel"),
    t("sensor_lens", SE, A, Key::L, "Overlay Objektiv (Vignettierung, Gitter)"),
    t("sensor_mosaic", SE, A, Key::G, "Mosaik mit Pixelgitter (ab 400 %)"),
    t("sensor_demosaic", SE, A, Key::V, "Demosaik-Verfahren weiterschalten"),
    ts("sensor_demosaic_n", SE, A, &[Key::Num1, Key::Num2, Key::Num3, Key::Num4], "Demosaik: RCD / Markesteijn 3 / Markesteijn 1 / bilinear"),
    // Print room (filmstrip of the print)
    t("ma_prev", Context::MergeArea, N, Key::ArrowLeft, "vorige Aufnahme"),
    t("ma_next", Context::MergeArea, N, Key::ArrowRight, "nächste Aufnahme"),
    t("ma_up", Context::MergeArea, N, Key::ArrowUp, "vorige Aufnahme"),
    t("ma_down", Context::MergeArea, N, Key::ArrowDown, "nächste Aufnahme"),
    t("ma_first", Context::MergeArea, N, Key::Home, "erste Aufnahme"),
    t("ma_last", Context::MergeArea, N, Key::End, "letzte Aufnahme"),
    t("ma_leave_out", Context::MergeArea, N, Key::X, "Aufnahme weglassen bzw. wieder aufnehmen"),
    t("ma_restack", Context::MergeArea, N, Key::S, "Stelle neu stapeln"),
    t("ma_paint", Context::MergeArea, N, Key::B, "Aus einer Aufnahme malen"),
    t("ma_used", Context::MergeArea, N, Key::H, "Verwendete Bereiche hervorheben ein/aus"),
    ts("ma_remove", Context::MergeArea, N, &[Key::Backspace, Key::Delete], "gewählte Korrektur löschen"),
    t("print_prev", PR, N, Key::ArrowLeft, "vorheriges Foto im Filmstreifen (die Vorschau zeigt seine Seite)"),
    t("print_next", PR, N, Key::ArrowRight, "nächstes Foto im Filmstreifen (die Vorschau zeigt seine Seite)"),
    ts("print_extend", PR, S, &[Key::ArrowLeft, Key::ArrowRight], "Auswahl im Filmstreifen erweitern / verkleinern"),
    t("print_select_all", PR, C, Key::A, "alle Fotos der Ansicht auswählen"),
    ts("print_deselect", PR, N, &[Key::Backspace, Key::Delete], "Haupt-Foto aus der Auswahl nehmen (nichts wird gelöscht)"),
    t("print_page_prev", PR, N, Key::PageUp, "vorige Seite"),
    t("print_page_next", PR, N, Key::PageDown, "nächste Seite"),
    t("print_zoom", PR, N, Key::Z, "Ganze Seite ↔ 1:1 (auch Leertaste, Klick auf die Seite)"),
    t("print_zoom_space", PR, N, Key::Space, "Ganze Seite ↔ 1:1"),
    t("print_zoom_200", PR, S, Key::Z, "2:1"),
    g("print_pan", PR, "Ziehen / Mausrad / Trackpad in 1:1", "Seite verschieben"),
    g("print_click", PR, "Klick / ⇧-Klick / ⌘-Klick im Filmstreifen", "Foto wählen / Bereich wählen / einzeln dazu oder weg"),
    // Import window (import_grid.rs): the grid of photos is chosen like the library's grid
    ts("import_move", IM, N, &[Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown], "Auswahl auf ein anderes Foto bewegen"),
    ts("import_extend", IM, S, &[Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown], "Bereich erweitern / verkleinern"),
    t("import_toggle", IM, N, Key::Space, "Import-Haken der ausgewählten Fotos umschalten"),
    t("import_big", IM, N, Key::E, "Einzelbild öffnen"),
    t("import_select_all", IM, C, Key::A, "alle Fotos der Ansicht auswählen"),
    t("import_select_none", IM, C, Key::D, "Auswahl aufheben"),
    t("import_select_none_alt", IM, CS, Key::A, "Auswahl aufheben"),
    g("import_click", IM, "Klick / ⇧-Klick / ⌘-Klick auf ein Foto", "Foto wählen / Bereich wählen / einzeln dazu oder weg"),
    g("import_band", IM, "Aufziehen", "Fotos im Rechteck wählen (⇧ dazu, ⌘ umschalten)"),
    // Slideshow (slideshow.rs): also stars, labels and P/X/U as everywhere
    t("slideshow_pause", SL, N, Key::Space, "Diashow anhalten / weiter"),
    t("slideshow_prev", SL, N, Key::ArrowLeft, "voriges Foto"),
    t("slideshow_next", SL, N, Key::ArrowRight, "nächstes Foto"),
    t("slideshow_info", SL, N, Key::I, "Infozeile ein/aus"),
    t("slideshow_end", SL, N, Key::Escape, "Diashow beenden"),
    // Sliders
    g("slider_double", U, "Regler: Doppelklick", "zurücksetzen"),
    g("slider_fine", U, "Regler: ⇧ beim Ziehen", "zehnmal feiner"),
    g("slider_alt", U, "Regler: ⌥ beim Ziehen", "zeigt im Foto, wo der Regler wirkt (Belichtung, Lichter, Schärfen, Leuchten …)"),
    g("slider_arrows", U, "Regler: Maus darüber + ↑/↓", "verstellen (⇧ grob, ⌥ fein)"),
    g("group_alt", U, "Gruppe: ⌥-Klick auf Überschrift", "Gruppe zurücksetzen"),
    g("histogram", E, "Histogramm ziehen", "Tiefen / Belichtung / Lichter verstellen"),
];

pub fn find(id: &str) -> Option<&'static Shortcut> {
    ALL.iter().find(|k| k.id == id)
}

fn modifier_text(m: Mods) -> String {
    modifier_text_for(m, mac_keys())
}

#[cfg(test)]
thread_local! {
    /// Tests: spell shortcuts as on Windows and Linux on this thread ([`mac_keys`]).
    pub static PC_KEYS_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Shortcuts are shown with the macOS symbols (⌘ ⇧ ⌥ ⌫). Test aid: `GRAINEO_PC_KEYS=1` (with `GRAINEO_DATA_DIR`)
/// shows them spelled out as on Windows and Linux ("Strg+⇧+Z"), for screenshots and width checks on a Mac.
pub fn mac_keys() -> bool {
    #[cfg(test)]
    if PC_KEYS_TEST.with(|c| c.get()) {
        return false;
    }
    cfg!(target_os = "macos") && !crate::menu::pc_keys_test()
}

fn modifier_text_for(m: Mods, mac: bool) -> String {
    // Windows and Linux: Ctrl instead of ⌘ (egui maps "command" to Ctrl there), modifier keys spelled out
    if !mac {
        let [ctrl, alt, shift] = crate::menu::i18n::pc_modifier_names();
        let mut s = String::new();
        for (held, name) in [(m.cmd, ctrl), (m.alt, alt), (m.shift, shift)] {
            if held {
                s += name;
                s.push('+');
            }
        }
        return s;
    }
    // macOS order: ⌥ ⇧ ⌘ (as in the system menus)
    let mut s = String::new();
    if m.alt {
        s.push('⌥');
    }
    if m.shift {
        s.push('⇧');
    }
    if m.cmd {
        s.push('⌘');
    }
    s
}

pub use crate::menu::i18n::spell_modifiers;

fn is_modifier_symbol(c: char) -> bool {
    matches!(c, '⌘' | '⌃' | '⌥' | '⇧')
}

/// A display text for this platform: on macOS unchanged, on Windows and Linux the modifier symbols spelled out in
/// the current language ("Strg+Z", "Ctrl+Z"). `tr` applies it, so every translated text follows it.
/// The key symbols ⌫ and ⏎ are spelled out too: the interface fonts have no glyph for them (only the macOS system
/// font does), elsewhere they showed as a box.
pub fn platform_text(text: &str) -> std::borrow::Cow<'_, str> {
    if mac_keys() || !text.chars().any(|c| is_modifier_symbol(c) || is_key_symbol(c)) {
        return std::borrow::Cow::Borrowed(text);
    }
    std::borrow::Cow::Owned(spell_keys(&spell_modifiers(text, crate::menu::i18n::pc_modifier_names()), [crate::tr("Rücktaste"), crate::tr("Enter")]))
}

fn is_key_symbol(c: char) -> bool {
    matches!(c, '⌫' | '⏎')
}

/// ⌫ and ⏎ by name (`names`: Backspace, Enter in the current language).
fn spell_keys(text: &str, names: [&str; 2]) -> String {
    text.replace('⌫', names[0]).replace('⏎', names[1])
}

pub fn key_text(k: Key) -> String {
    match k {
        Key::Enter => "↩".into(),
        Key::Space => crate::tr("Leertaste").into(),
        Key::Escape => "Esc".into(),
        Key::Tab => "Tab".into(),
        Key::Backspace if mac_keys() => "⌫".into(),
        Key::Backspace => crate::tr("Rücktaste").into(),
        Key::Backslash => "\\".into(),
        // the key left of 1: shown as engraved on a German keyboard ("^"); the locales give "`" for US keyboards
        Key::Backtick => crate::tr("^").into(),
        Key::OpenBracket => "[".into(),
        Key::CloseBracket => "]".into(),
        Key::Comma => ",".into(),
        Key::Period => ".".into(),
        Key::Slash => "/".into(),
        Key::Quote => "'".into(),
        Key::ArrowUp => "↑".into(),
        Key::ArrowDown => "↓".into(),
        Key::ArrowLeft => "←".into(),
        Key::ArrowRight => "→".into(),
        k => k.symbol_or_name().to_string(),
    }
}

/// Display text of a trigger, e.g. "⌘⇧E" or "1 … 5".
pub fn display_of(a: &Trigger) -> String {
    match a {
        Trigger::KeyPress(m, k) => format!("{}{}", modifier_text(*m), key_text(*k)),
        Trigger::Shortcuts(m, ks) => format!("{}{}", modifier_text(*m), ks.iter().map(|k| key_text(*k)).collect::<Vec<_>>().join(" ")),
        // a Mac keyboard often has no Home/End/Page keys: they are fn with the arrows
        Trigger::Geste("Pos1 / Ende") if mac_keys() => "fn ← / fn →".into(),
        Trigger::Geste("Bild↑ / Bild↓") if mac_keys() => "fn ↑ / fn ↓".into(),
        Trigger::Geste(t) => crate::tr(t).to_string(),
    }
}

/// Display text of a shortcut by its ID.
pub fn display(id: &str) -> String {
    find(id).map(|k| display_of(&k.trigger)).unwrap_or_default()
}

/// Display one member of a multi-key shortcut.
pub fn display_index(id: &str, index: usize) -> String {
    match find(id).map(|s| s.trigger) {
        Some(Trigger::Shortcuts(m, keys)) => keys.get(index).map(|k| display_of(&Trigger::KeyPress(m, *k))).unwrap_or_default(),
        _ => String::new(),
    }
}

/// Was the shortcut pressed this frame? Modifiers must match exactly; which key an event stands for decides
/// [`layout::stands_for`] (the letter on the key, not its place).
pub fn pressed(ctx: &egui::Context, id: &str) -> bool {
    let Some(k) = find(id) else { return false };
    let Trigger::KeyPress(m, key) = k.trigger else { return false };
    combo_pressed(ctx, m, key)
}

/// Key and modifiers of a single-key shortcut (for keys that are held, not pressed: [`crate::compare_view::Peek`]).
pub fn key_of(id: &str) -> Option<(Mods, Key)> {
    match find(id)?.trigger {
        Trigger::KeyPress(m, k) => Some((m, k)),
        _ => None,
    }
}

/// Which of the keys of a multi-key shortcut was pressed (index)?
pub fn which(ctx: &egui::Context, id: &str) -> Option<usize> {
    let k = find(id)?;
    let Trigger::Shortcuts(m, keys) = k.trigger else { return None };
    keys.iter().position(|&key| combo_pressed(ctx, m, key))
}

fn combo_pressed(ctx: &egui::Context, m: Mods, key: Key) -> bool {
    if ctx.egui_wants_keyboard_input() {
        return false;
    }
    ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, repeat: false, .. }) && is_combo(e, m, key)))
}

/// Is this key event (pressed, repeated or let go) one of the shortcut's keys?
pub fn is_key_of(e: &egui::Event, id: &str) -> bool {
    match find(id).map(|s| s.trigger) {
        Some(Trigger::KeyPress(m, key)) => is_combo(e, m, key),
        Some(Trigger::Shortcuts(m, keys)) => keys.iter().any(|&key| is_combo(e, m, key)),
        _ => false,
    }
}

/// Is `e` an event of this key with exactly these modifier keys?
fn is_combo(e: &egui::Event, m: Mods, key: Key) -> bool {
    match e {
        egui::Event::Key { key: k, physical_key, modifiers, .. } => {
            layout::stands_for(key, *k, *physical_key, modifiers.alt, &layout::current()) && modifiers.command == m.cmd && modifiers.shift == m.shift && modifiers.alt == m.alt
        }
        _ => false,
    }
}

/// Esc alone (no modifier): the key that ends the innermost layer.
pub fn escape(ctx: &egui::Context) -> bool {
    combo_pressed(ctx, N, Key::Escape)
}

/// Which key of the table a key event stands for, on every keyboard layout.
///
/// egui reports the logical key (the letter printed on the key) and the physical one (its place, named as on a US
/// keyboard). A letter shortcut means the printed letter: ⇧Z on a German keyboard is ⇧Z, not ⇧Y. Where the system
/// gives no logical key, egui falls back to the place: always with ⌥ on macOS (⌥C types "ç"), and for layouts
/// without Latin letters. For ⌥ the letter then comes from the layout learned from the keys typed without ⌥
/// ([`observe`]); before any such key was typed, the place counts.
pub mod layout {
    use eframe::egui::{self, Key};
    use std::sync::Mutex;

    const LETTERS: [Key; 26] = [
        Key::A, Key::B, Key::C, Key::D, Key::E, Key::F, Key::G, Key::H, Key::I, Key::J, Key::K, Key::L, Key::M, Key::N, Key::O, Key::P, Key::Q,
        Key::R, Key::S, Key::T, Key::U, Key::V, Key::W, Key::X, Key::Y, Key::Z,
    ];

    fn letter(k: Key) -> Option<usize> {
        LETTERS.iter().position(|l| *l == k)
    }

    /// The letter printed at each place (index: place as on a US keyboard); `None`: not seen yet.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Layout([Option<Key>; 26]);

    impl Layout {
        /// A key typed without ⌥: its logical key is the letter printed at this place.
        pub fn learn(&mut self, key: Key, physical: Option<Key>) {
            if let (Some(_), Some(place)) = (letter(key), physical.and_then(letter)) {
                self.0[place] = Some(key);
            }
        }

        fn letter_at(&self, place: Key) -> Key {
            letter(place).and_then(|i| self.0[i]).unwrap_or(place)
        }
    }

    /// Does the event (`key`, `physical`, ⌥ held or not) stand for the table's key `want`?
    pub fn stands_for(want: Key, key: Key, physical: Option<Key>, alt: bool, layout: &Layout) -> bool {
        if letter(want).is_some() {
            // with ⌥ and no logical key of its own the event names the place: the letter printed there
            let fell_back = alt && physical == Some(key);
            return if fell_back { layout.letter_at(key) == want } else { key == want };
        }
        // other keys also by their place (German ⇧, arrives as ";"), unless the key typed is a letter
        key == want || (physical == Some(want) && letter(key).is_none())
    }

    static LEARNED: Mutex<Layout> = Mutex::new(Layout([None; 26]));

    /// The layout learned so far.
    pub fn current() -> Layout {
        *LEARNED.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Call from the raw input hook: learns the layout from the keys of this frame.
    pub fn observe(raw: &egui::RawInput) {
        for e in &raw.events {
            if let egui::Event::Key { key, physical_key, pressed: true, modifiers, .. } = e {
                // ⌥ and the control key change the character the system reports
                if modifiers.alt || (modifiers.ctrl && !modifiers.command) {
                    continue;
                }
                LEARNED.lock().unwrap_or_else(|e| e.into_inner()).learn(*key, *physical_key);
            }
        }
    }
}

/// Width of the key column in the overview.
const KEY_COL: f32 = 96.0;

/// Overview window (⌘K), generated from the table, grouped by context.
pub fn window(ctx: &egui::Context, open: &mut bool) {
    if !*open {
        return;
    }
    let height = ctx.content_rect().height() * 0.7;
    // a function that is not there has no key either
    let there = |k: &&Shortcut| !k.id.starts_with("second_window") || crate::second_window::available();
    let a = crate::dialog::show(ctx, "tasten", &crate::trf!("{a} Tastenkürzel", a = ALL.iter().filter(there).count()), 520.0, |ui| {
        crate::dialog::text(ui, crate::tr("Einzelne Buchstaben wirken nur ohne aktives Eingabefeld."));
        egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
            for kx in [Context::Everywhere, Context::Raster, Context::Compare, Context::SingleImage, Context::Sensor, Context::PrintRoom, Context::Slideshow, Context::ImportWindow] {
                ui.add_space(8.0);
                crate::lr::subheading(ui, kx.title());
                // a narrow key column (the keys need at most about 80 pt) and the effect wrapping in the rest, so
                // no description is cut off
                let w = ui.available_width();
                for k in ALL.iter().filter(there).filter(|k| k.context == kx) {
                    ui.allocate_ui_with_layout(egui::vec2(w, 0.0), egui::Layout::left_to_right(egui::Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        ui.allocate_ui_with_layout(egui::vec2(KEY_COL, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.set_width(KEY_COL);
                            ui.add(egui::Label::new(egui::RichText::new(display_of(&k.trigger)).monospace().color(crate::lr::TEXT_STRONG())).wrap());
                        });
                        let effect = if k.id == "show_in_finder" { crate::system::show_label() } else { crate::tr(k.effect) };
                        ui.add(egui::Label::new(egui::RichText::new(effect).color(crate::lr::TEXT())).wrap());
                    });
                    ui.add_space(3.0);
                }
            }
        });
    }, crate::dialog::Buttons::close());
    if a != crate::dialog::Answer::Open {
        *open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_combos(a: &Trigger) -> Vec<(Mods, Key)> {
        match a {
            Trigger::KeyPress(m, k) => vec![(*m, *k)],
            Trigger::Shortcuts(m, ks) => ks.iter().map(|k| (*m, *k)).collect(),
            Trigger::Geste(_) => Vec::new(),
        }
    }

    /// Deliberate overlaps: ⌘F searches the settings while they are open (modal), the library otherwise;
    /// in the darkroom ⌘+ / ⌘− zoom the grain loupe instead of the photo (main.rs `zoom_shortcuts`);
    /// German ⇧⌘0 arrives as ⇧⌘= with the physical key 0 (prefs::scale_shortcuts checks the reset first);
    /// L dims the lights everywhere, but the open comparison takes it first for its coupling (photo_compare_ui.rs).
    /// while the crop tool is open ↩ applies it and X swaps its orientation (main.rs `shortcuts` ends before the
    /// stacks and the rating see them).
    const SHADOWED: &[(&str, &str)] = &[("prefs_search", "search"), ("image_zoom_in", "dk_zoom_plus"), ("image_zoom_in_us", "dk_zoom_equals"), ("image_zoom_out", "dk_zoom_minus"), ("slideshow", "cmp_finish"), ("cmp_coupled", "lights_out"), ("stack_open_enter", "crop_apply"), ("reject", "crop_swap")];

    /// Events as egui-winit reports them: the logical key if the system names one, else the place.
    fn event(label: Option<Key>, place: Key) -> (Key, Option<Key>) {
        (label.unwrap_or(place), Some(place))
    }

    fn qwertz() -> layout::Layout {
        let mut l = layout::Layout::default();
        // typed once without ⌥: the keys labelled Z and Y (places Y and Z of a US keyboard)
        l.learn(Key::Z, Some(Key::Y));
        l.learn(Key::Y, Some(Key::Z));
        l
    }

    #[test]
    fn letters_follow_the_label_on_qwerty() {
        let l = layout::Layout::default();
        for alt in [false, true] {
            // ⌥Y on macOS has no logical key ("¥"): the place stands for it
            let (k, p) = event((!alt).then_some(Key::Y), Key::Y);
            assert!(layout::stands_for(Key::Y, k, p, alt, &l));
            assert!(!layout::stands_for(Key::Z, k, p, alt, &l));
        }
    }

    #[test]
    fn letters_follow_the_label_on_qwertz() {
        let l = qwertz();
        // ⇧Z: the key labelled Z lies at the place of Y; it is Z (redo, zoom), never Y (snapshot)
        let (k, p) = event(Some(Key::Z), Key::Y);
        assert!(layout::stands_for(Key::Z, k, p, false, &l));
        assert!(!layout::stands_for(Key::Y, k, p, false, &l));
        // ⌥ + the key labelled Z: no logical key, egui reports the place (Y); it is still Z
        let (k, p) = event(None, Key::Y);
        assert!(layout::stands_for(Key::Z, k, p, true, &l));
        assert!(!layout::stands_for(Key::Y, k, p, true, &l), "⌥Z must not swap the comparison's sides (⌥Y)");
        // ⌥ + the key labelled Y (place Z) is ⌥Y
        let (k, p) = event(None, Key::Z);
        assert!(layout::stands_for(Key::Y, k, p, true, &l));
        // letters that lie where they lie on a US keyboard are untouched
        let (k, p) = event(None, Key::A);
        assert!(layout::stands_for(Key::A, k, p, true, &l));
    }

    #[test]
    fn alt_falls_back_to_the_place_until_the_layout_is_known() {
        let (k, p) = event(None, Key::C);
        assert!(layout::stands_for(Key::C, k, p, true, &layout::Layout::default()));
    }

    #[test]
    fn other_keys_also_count_by_their_place() {
        let l = qwertz();
        // German ⇧, arrives as ";" at the place of the comma
        assert!(layout::stands_for(Key::Comma, Key::Semicolon, Some(Key::Comma), false, &l));
        // a layout without Latin letters: no logical key, the place counts
        assert!(layout::stands_for(Key::G, Key::G, Some(Key::G), false, &layout::Layout::default()));
        // a letter typed at the place of a punctuation key (AZERTY "m") is not that punctuation key
        assert!(!layout::stands_for(Key::Semicolon, Key::M, Some(Key::Semicolon), false, &l));
        assert!(layout::stands_for(Key::M, Key::M, Some(Key::Semicolon), false, &l));
    }


    #[test]
    fn no_duplicate_bindings() {
        let mut errors = Vec::new();
        for (i, a) in ALL.iter().enumerate() {
            for b in &ALL[i + 1..] {
                if !a.context.overlaps(b.context) || SHADOWED.contains(&(a.id, b.id)) {
                    continue;
                }
                for x in key_combos(&a.trigger) {
                    if key_combos(&b.trigger).contains(&x) {
                        errors.push(format!("{} ({:?}) und {} ({:?}): {}", a.id, a.context, b.id, b.context, display_of(&a.trigger)));
                    }
                }
            }
        }
        assert!(errors.is_empty(), "Bound twice:\n{}", errors.join("\n"));
    }

    #[test]
    fn pc_spelling_of_modifiers() {
        let n = ["Strg", "Alt", "⇧"];
        assert_eq!(spell_modifiers("⌘Z holt alles zurück.", n), "Strg+Z holt alles zurück.");
        assert_eq!(spell_modifiers("⇧⌘Y färbt", n), "Strg+⇧+Y färbt");
        assert_eq!(spell_modifiers("⌘-/⇧-Klick", n), "Strg-/⇧-Klick");
        assert_eq!(spell_modifiers("⌥ beim Ziehen: fein", n), "Alt beim Ziehen: fein");
        assert_eq!(spell_modifiers("auch ⌃⌥I", n), "auch Strg+Alt+I");
        assert_eq!(spell_modifiers("⌘+ und ⌘−", n), "Strg++ und Strg+−");
        assert_eq!(spell_modifiers("(⌥-Klick: alle)", n), "(Alt-Klick: alle)");
        assert_eq!(spell_modifiers("ohne Taste", n), "ohne Taste");
        assert_eq!(spell_modifiers("⌘Z", ["Ctrl", "Alt", "Shift"]), "Ctrl+Z");
        assert_eq!(spell_keys(&spell_modifiers("⌥⌘⌫", n), ["Rücktaste", "Enter"]), "Strg+Alt+Rücktaste");
        assert_eq!(spell_keys("⌫ / Entf, ⏎ übernimmt", ["Backspace", "Enter"]), "Backspace / Entf, Enter übernimmt");
    }

    #[test]
    fn pc_spelling_is_a_fixed_point() {
        let n = ["Strg", "Alt", "⇧"];
        // already spelled with a symbol name: unchanged (Issue #49: "⇧+F" became "⇧++F")
        assert_eq!(spell_modifiers("⇧+F", n), "⇧+F");
        assert_eq!(spell_modifiers("Strg+⇧+U", n), "Strg+⇧+U");
        assert_eq!(spell_modifiers("Tipp (⇧+F)", n), "Tipp (⇧+F)");
        assert_eq!(spell_modifiers("⇧F", n), "⇧+F");
        assert_eq!(spell_modifiers("⌘+", n), "Strg++");
        assert_eq!(spell_modifiers("⌘⇧+", n), "Strg+⇧++");
        for names in [["Strg", "Alt", "⇧"], ["Ctrl", "Alt", "Shift"], ["Ctrl", "Alt", "⇧"]] {
            for k in ALL {
                let shown = display(k.id);
                let once = spell_modifiers(&shown, names);
                let tip = format!("Tipp ({shown})");
                let tip_once = spell_modifiers(&tip, names);
                assert_eq!(spell_modifiers(&once, names), once, "{}", k.id);
                assert_eq!(spell_modifiers(&tip_once, names), tip_once, "{}", k.id);
                let plus_key = shown.ends_with('+');
                assert!(plus_key || !tip_once.contains("++"), "{}: {tip_once}", k.id);
            }
        }
    }

    #[test]
    fn modifier_text_per_platform() {
        let all = Mods { cmd: true, alt: true, shift: true };
        assert_eq!(modifier_text_for(all, true), "⌥⇧⌘");
        // German UI in tests: the keys themselves
        assert_eq!(modifier_text_for(all, false), "Strg+Alt+⇧+");
        assert!(!modifier_text_for(Mods { cmd: true, alt: false, shift: false }, false).contains('⌘'));
        #[cfg(not(target_os = "macos"))]
        assert_eq!(display("open_folder").chars().filter(|c| "⌘⌥⇧".contains(*c)).count(), 0);
    }

    #[test]
    fn navigator_has_its_own_key() {
        // N belongs to "compare_open"; the navigator takes ⇧N and the menu entry shows it
        assert_eq!(key_of("navigator"), Some((S, Key::N)));
        assert_eq!(find("navigator").map(|k| k.context), Some(Context::SingleImage));
    }

    #[test]
    fn ids_unique() {
        for (i, a) in ALL.iter().enumerate() {
            assert!(ALL[i + 1..].iter().all(|b| b.id != a.id), "duplicate ID: {}", a.id);
        }
    }
}
