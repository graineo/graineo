//! The interface side of the colour label names ([`library::label_names`] owns them): the names as shown (translated
//! built-in sets, own names), the tooltips of the label cells, the settings group "Farbetiketten" and the context
//! menu entry that opens it. Photos keep only the number; renaming changes no photo.

use crate::lr;
use library::label_names::{LabelNames, Set, MAX_CHARS};
use std::sync::{Mutex, Once};

/// Translated name of the settings group (also the search text that opens it).
const GROUP: &str = "Farbetiketten";

static TEST_PRESET: Once = Once::new();

/// Translation keys of the workflow names carry this context, so they never collide with the same German word
/// elsewhere ("Auswahl", "Prüfen"); German shows the word without it.
const WORKFLOW_CONTEXT: &str = "Etikettensatz Arbeitsablauf: ";

/// A built-in word of a set in the interface language.
pub fn word(k: &str) -> String {
    if library::label_names::WORKFLOW_WORDS.contains(&k) && !k.is_empty() {
        let key = format!("{WORKFLOW_CONTEXT}{k}");
        let t = crate::tr(&key);
        t.strip_prefix(WORKFLOW_CONTEXT).unwrap_or(t).to_string()
    } else {
        crate::tr(k).to_string()
    }
}

/// The active names; applies the test preset once (`GRAINEO_LABEL_NAMES`, only with `GRAINEO_DATA_DIR`) and hands
/// the workflow words of the interface language to the library whenever the language changes.
pub fn names() -> LabelNames {
    TEST_PRESET.call_once(apply_test_preset);
    static LANGUAGE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
    let generation = crate::menu::i18n::generation();
    if LANGUAGE.swap(generation, std::sync::atomic::Ordering::Relaxed) != generation {
        library::label_names::set_words(words());
    }
    library::label_names::active()
}

fn words() -> library::label_names::Words {
    let mut w = library::label_names::Words::default();
    for n in 1..=5u8 {
        let k = library::label_names::WORKFLOW_WORDS[n as usize];
        w.workflow_shown[n as usize - 1] = word(k);
        for t in crate::menu::i18n::tr_every(&format!("{WORKFLOW_CONTEXT}{k}")) {
            w.workflow_any.push((n, t.strip_prefix(WORKFLOW_CONTEXT).unwrap_or(&t).to_string()));
        }
    }
    w
}

/// Test aid for screenshots: `GRAINEO_LABEL_NAMES="workflow"` or `"custom:Kunde|Druck||Archiv|…"` sets the names
/// for this run without storing them.
fn apply_test_preset() {
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return;
    }
    let Ok(v) = engine::env::var("GRAINEO_LABEL_NAMES") else { return };
    let mut n = LabelNames::default();
    if v == "workflow" {
        n.set = Set::Workflow;
    } else if let Some(list) = v.strip_prefix("custom:") {
        n.set = Set::Custom;
        for (i, t) in list.split('|').take(5).enumerate() {
            n.custom[i] = library::label_names::normalize(t);
        }
    }
    library::label_names::set_active(n);
}

/// Shown name of label `n` (1–5), empty for 0.
pub fn name(n: u8) -> String {
    names().name(n, word)
}

/// Name cut to `max` characters with "…" (lists and chips; the cells stay pure colour fields).
pub fn short(n: u8, max: usize) -> String {
    cut(&name(n), max)
}

fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect::<String>().trim_end().to_string();
        t.push('…');
        t
    }
}

/// Tooltip of a label cell: "Etikett Kunde (6)" (shortcut 6–9 for labels 1–4 where it applies).
pub fn tip(n: u8, with_key: bool) -> String {
    let t = crate::trf!("Etikett {a}", a = name(n));
    if with_key && (1..=4).contains(&n) {
        format!("{t} ({})", n + 5)
    } else {
        t
    }
}

/// Tooltips of the five cells (index 0 = label 1).
pub fn tips(with_key: bool) -> Vec<String> {
    (1..=5u8).map(|n| tip(n, with_key)).collect()
}

/// Display text of several chosen labels ("Kunde, Blau").
pub fn list(bits: u8) -> String {
    (1..=5u8).filter(|n| bits & (1 << n) != 0).map(name).collect::<Vec<_>>().join(", ")
}

/// Draws the five label cells (`draw`, any cell style) and gives them the context menu "Etiketten benennen …"
/// (right click; the cells keep their own left click). The one way every label row offers renaming.
pub fn cells<R>(ui: &mut egui::Ui, id_salt: &str, draw: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let r = ui.scope(draw);
    let hover = ui.interact(r.response.rect, ui.scope_id().with(("label-rename", id_salt)), egui::Sense::hover());
    let test = test_menu(id_salt);
    let open = (hover.contains_pointer() && ui.input(|i| i.pointer.secondary_clicked())) || test;
    let popup = egui::Popup::menu(&hover).open_memory(open.then_some(egui::containers::SetOpenCommand::Bool(true)));
    // at the pointer as context menus are; the test aid has no pointer and places it below the cells
    let popup = if test { popup.align(egui::RectAlign::BOTTOM_START) } else { popup.at_pointer_fixed() };
    popup.show(|ui| {
        if lr::menu_item(ui, crate::tr("Etiketten benennen …"), "", true) {
            open_settings();
        }
    });
    if let Some(tip) = test_tip(id_salt) {
        // screenshot aid: the tooltip of one cell as under the pointer (cell n of five, evenly wide)
        let rect = r.response.rect;
        let w = rect.width() / 5.0;
        let cell = egui::Rect::from_min_size(egui::pos2(rect.left() + w * (tip - 1) as f32, rect.top()), egui::vec2(w, rect.height()));
        let tooltip = egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), ui.scope_id().with(("label-test-tip", id_salt)), cell);
        tooltip.show(|ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            ui.label(egui::RichText::new(self::tip(tip, false)).size(lr::UI_SIZE - 0.5).color(lr::TEXT()))
        });
    }
    r.inner
}

/// Test aid `GRAINEO_LABEL_TEST="menu=<row>[@s];tip=<row>:<n>[@s]"` (only with `GRAINEO_DATA_DIR`): opens the context menu
/// of a label row / shows the tooltip of cell n, from s seconds on (default 4). Rows: `info`, `toolbar`, `filter`,
/// `strip`, `import`.
fn test_spec(kind: &str, row: &str) -> Option<String> {
    engine::env::var_os("GRAINEO_DATA_DIR")?;
    let spec = engine::env::var("GRAINEO_LABEL_TEST").ok()?;
    spec.split(';').find_map(|part| {
        let v = part.strip_prefix(kind)?.strip_prefix('=')?;
        let (v, at) = v.split_once('@').map_or((v, 4.0), |(v, s)| (v, s.parse().unwrap_or(4.0)));
        let (r, rest) = v.split_once(':').unwrap_or((v, ""));
        (r == row && seconds() >= at).then(|| rest.to_string())
    })
}

/// Seconds since the first label row was drawn (about the start of the window).
fn seconds() -> f64 {
    static START: std::sync::OnceLock<sysdirs::clock::Instant> = std::sync::OnceLock::new();
    START.get_or_init(sysdirs::clock::Instant::now).elapsed().as_secs_f64()
}

fn test_menu(row: &str) -> bool {
    test_spec("menu", row).is_some()
}

fn test_tip(row: &str) -> Option<u8> {
    test_spec("tip", row)?.parse().ok().filter(|n| (1..=5).contains(n))
}

pub fn open_settings() {
    crate::prefs::open_row("Bibliothek", crate::tr(GROUP));
}

/// Serializes the background writes (the last one carries the newest names).
static SAVE: Mutex<()> = Mutex::new(());

/// Makes `n` active at once and stores it in the library in the background (the interface never waits for the
/// database).
fn save(n: LabelNames) {
    library::label_names::set_active(n);
    sysdirs::thread::spawn(|| {
        let _user = library::conn::as_user();
        let _g = SAVE.lock().unwrap_or_else(|e| e.into_inner());
        let newest = library::label_names::active();
        match library::db::Db::standard() {
            Ok(db) => {
                if let Err(e) = newest.store(&db.conn) {
                    crate::log(&format!("label names: {e}"));
                }
            }
            Err(e) => crate::log(&format!("label names: {e}")),
        }
    });
}

/// Make `n` the active label names and store them (renaming after another program, `foreign_ui_prefs.rs`).
pub fn save_names(n: LabelNames) {
    save(n);
}

/// Settings → Library, group "Farbetiketten": the set and one field per colour.
pub fn prefs_group(ui: &mut egui::Ui) {
    crate::prefs::group(ui, crate::tr(GROUP), |ui| {
        let mut n = names();
        crate::prefs::row(ui, crate::tr("Namen"), None, |ui| {
            let mut set = n.set;
            if lr::segmented(ui, &mut set, &[(Set::Colors, "Farben"), (Set::Workflow, "Arbeitsablauf"), (Set::Custom, "Eigene")]) {
                n.set = set;
                save(n.clone());
            }
        });
        for c in 1..=5u8 {
            crate::prefs::separator(ui);
            let colour = library::label_names::COLOR_WORDS[c as usize];
            crate::prefs::row(ui, crate::tr(colour), None, |ui| {
                let id = ui.make_persistent_id(("label-name-field", c));
                let focused = ui.memory(|m| m.has_focus(id));
                let shown = match n.set {
                    Set::Custom => n.custom[c as usize - 1].clone(),
                    Set::Workflow => n.name(c, word),
                    Set::Colors => String::new(),
                };
                // while typing the raw text stays (spaces inside a name); the stored name is normalized
                let mut text = if focused { ui.data(|d| d.get_temp::<String>(id)).unwrap_or(shown) } else { shown };
                let r = lr::edit_field(ui, egui::TextEdit::singleline(&mut text).id(id).char_limit(MAX_CHARS).desired_width(200.0).hint_text(crate::tr(colour)));
                if r.has_focus() {
                    ui.data_mut(|d| d.insert_temp(id, text.clone()));
                }
                if r.changed() {
                    n.set_custom(c, &text, word);
                    save(n.clone());
                }
                let (dot, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                ui.painter().rect_filled(dot.shrink(1.0), 2.0, lr::LABEL(c));
            });
        }
        if library::store::write_sidecars() && n.set != Set::Colors {
            ui.add(egui::Label::new(egui::RichText::new(crate::tr("Andere Programme zeigen Fotos mit eigenen Namen ohne Farbe.")).small().color(lr::TEXT_DIM())).wrap());
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn cut_long_names() {
        for (s, max, want) in [("Kunde", 10, "Kunde"), ("Hochzeit Müller", 10, "Hochzeit…"), ("abcdefghij", 10, "abcdefghij"), ("abcdefghijk", 10, "abcdefghi…")] {
            assert_eq!(super::cut(s, max), want, "{s}");
        }
    }
}
