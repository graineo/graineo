//! The choice of the metadata source as a segment (Neuere · Foto · XMP-Datei): one widget for the import window (group
//! Metadaten under "Mehr …") and for "Begleitdateien einlesen …" in the settings. What the values mean:
//! [`library::meta_source`].

use library::meta_source::MetaSource;

use crate::lr;

/// The label of the row.
pub const LABEL: &str = "Quelle";

/// Capitalized first letter (the word "Foto" is shared with plural counts and translated in lower case).
fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn name(m: MetaSource) -> String {
    match m {
        MetaSource::Newer => crate::tr("Neuere").to_string(),
        MetaSource::Photo => capital(&crate::tr("Foto")),
        MetaSource::SidecarFile => crate::tr("XMP-Datei").to_string(),
    }
}

/// The words after the group title in the summary line: nothing for the default.
pub fn summary(m: MetaSource) -> Option<String> {
    (m != MetaSource::Newer).then(|| name(m))
}

/// The segment; `true` when the choice changed.
pub fn choice(ui: &mut egui::Ui, value: &mut MetaSource) -> bool {
    let names: Vec<String> = MetaSource::ALL.iter().map(|m| name(*m)).collect();
    let opts: Vec<(MetaSource, &str)> = MetaSource::ALL.iter().zip(&names).map(|(m, n)| (*m, n.as_str())).collect();
    let tips = ["Je Foto die zuletzt geänderten Metadaten", "Metadaten aus der Bilddatei bevorzugen", "Metadaten aus der XMP-Begleitdatei bevorzugen"];
    lr::segmented_tips(ui, value, &opts, &tips, 8.0)
}
