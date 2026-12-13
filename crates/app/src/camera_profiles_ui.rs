//! Settings → Entwickeln → "Kameraprofile (DCP)": graineo's own folder of camera profiles (`raw::dcp::own_dir`).
//! Adding copies chosen `.dcp` files into it after checking them (`raw::dcp::add_own`), the list shows the copies with
//! their camera, removing moves a copy to the Trash. Which folders are searched is decided by `raw::dcp` alone; the
//! profiles then appear in the look browser of the photos of that camera.

use std::sync::Mutex;

use crate::lr;
use crate::prefs::{group, row, separator, value, Signal};

const ADD: &str = "prefs-dcp-add";

#[derive(Default)]
struct State {
    /// own profiles (read when the page is first drawn and after every change)
    list: Option<Vec<raw::dcp::OwnProfile>>,
    /// last result: (ok, text)
    message: Option<(bool, String)>,
}

static STATE: Mutex<State> = Mutex::new(State { list: None, message: None });

fn reload(st: &mut State) {
    st.list = Some(raw::dcp::own_profiles());
    raw::dcp::refresh();
}

/// Adds the chosen files; one line of result.
fn add(paths: &[std::path::PathBuf]) -> (bool, String) {
    let (mut added, mut twins, mut bad) = (Vec::new(), Vec::new(), Vec::new());
    for p in paths {
        match raw::dcp::add_own(p) {
            Ok(raw::dcp::Added::New(o)) => added.push(o),
            Ok(raw::dcp::Added::Duplicate(o)) => twins.push(o),
            Err(e) => {
                engine::log(&format!("camera profile not added: {}: {e}", p.display()));
                bad.push(p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            }
        }
    }
    let mut parts = Vec::new();
    match added.as_slice() {
        [] => {}
        [o] => parts.push(crate::trf!("„{a}“ für {b} hinzugefügt", a = o.name, b = o.camera)),
        v => parts.push(crate::trf!("{n} Kameraprofile hinzugefügt", n = v.len())),
    }
    match twins.as_slice() {
        [] => {}
        [o] => parts.push(crate::trf!("„{a}“ ist schon vorhanden", a = o.name)),
        v => parts.push(crate::trf!("{n} schon vorhanden", n = v.len())),
    }
    match bad.as_slice() {
        [] => {}
        [n] => parts.push(crate::trf!("„{a}“ ist kein lesbares Kameraprofil", a = n)),
        v => parts.push(crate::trf!("{n} Dateien sind keine lesbaren Kameraprofile", n = v.len())),
    }
    (bad.is_empty(), parts.join(" · "))
}

/// The group on the "Entwickeln" page.
pub fn settings_group(ui: &mut egui::Ui) {
    let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if st.list.is_none() {
        reload(&mut st);
    }
    if let Some(paths) = crate::file_dialog::fetch(ADD) {
        st.message = Some(add(&paths));
        reload(&mut st);
    }
    let mut trash: Option<raw::dcp::OwnProfile> = None;
    group(ui, crate::tr("Kameraprofile (DCP)"), |ui| {
        let n = st.list.as_ref().map_or(0, Vec::len);
        row(ui, crate::tr("Eigene Kameraprofile"), Some(crate::tr("Erscheinen in der Profilwahl der Fotos dieser Kamera, zusammen mit installierten Adobe- und RawTherapee-Profilen (nur gelesen)")), |ui| {
            value(ui, &format!("{n}"), if n > 0 { Signal::Green } else { Signal::Gray });
        });
        separator(ui);
        let note = st.message.as_ref().map(|(_, t)| t.clone());
        row(ui, crate::tr("Profilordner"), note.as_deref(), |ui| {
            let r = lr::secondary_button(ui, None, crate::system::show_label());
            lr::hover_tip(ui, &r, crate::tr("Ordner der eigenen Kameraprofile zeigen"));
            if r.clicked() {
                if let Some(d) = raw::dcp::own_dir() {
                    let _ = sysdirs::vfs::create_dir_all(&d);
                    crate::system::open(&d);
                }
            }
            let r = lr::secondary_button(ui, None, "Kameraprofil hinzufügen …");
            lr::hover_tip(ui, &r, crate::tr("DCP-Dateien wählen; sie werden geprüft und in den eigenen Ordner kopiert"));
            if r.clicked() {
                crate::file_dialog::files(ui.ctx(), ADD, |d| d.set_title(crate::tr("Kameraprofil hinzufügen")).add_filter(crate::tr("Kameraprofil (DCP)"), &["dcp", "DCP"]));
            }
        });
        for o in st.list.iter().flatten() {
            separator(ui);
            row(ui, &o.name, Some(&o.camera), |ui| {
                let r = lr::secondary_button(ui, None, "In den Papierkorb");
                lr::hover_tip(ui, &r, crate::tr("Nur die eigene Kopie; im Papierkorb wiederherstellbar"));
                if r.clicked() {
                    trash = Some(o.clone());
                }
            });
        }
    });
    if let Some(o) = trash.filter(|o| raw::dcp::is_own(&o.path)) {
        st.message = Some(match crate::system::trash::delete(&o.path) {
            Ok(()) => (true, crate::trf!("„{a}“ liegt im Papierkorb", a = o.name)),
            Err(e) => (false, e.to_string()),
        });
        reload(&mut st);
    }
}
