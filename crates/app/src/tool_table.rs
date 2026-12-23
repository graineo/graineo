//! Metadata shared by tool trays and rails.

use crate::{lr, workspace::ToolTab};

pub(crate) const ALL: [ToolTab; 12] = [ToolTab::Info, ToolTab::Order, ToolTab::Edit, ToolTab::FilmLook, ToolTab::History, ToolTab::Crop, ToolTab::Masks, ToolTab::Retouch, ToolTab::Merge, ToolTab::Versions, ToolTab::Activity, ToolTab::Sensor];

/// The one order of the left rail, the same in every surface and every view: Photos, the look, Darkroom and Print
/// (the area points), then the fach points in this order, then the tasks at the foot. The look stands between Photos
/// and Darkroom ([`stands_with_areas`]). The only owner of this order: placements sort by it, the rail draws by it.
pub(crate) const LEFT_ORDER: [ToolTab; 12] = [ToolTab::FilmLook, ToolTab::Info, ToolTab::Order, ToolTab::Edit, ToolTab::Versions, ToolTab::History, ToolTab::Crop, ToolTab::Masks, ToolTab::Retouch, ToolTab::Merge, ToolTab::Sensor, ToolTab::Activity];

/// Position of `tool` in [`LEFT_ORDER`].
pub(crate) fn left_rank(tool: ToolTab) -> usize { LEFT_ORDER.iter().position(|t| *t == tool).unwrap_or(LEFT_ORDER.len()) }

/// The look is drawn in the group of the area points, between Photos and Darkroom (when it stands on the left).
pub(crate) fn stands_with_areas(tool: ToolTab) -> bool { tool == ToolTab::FilmLook }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Group { Trays, Tasks }

pub(crate) struct ToolInfo {
    pub title: &'static str,
    pub icon: lr::Icon,
    pub tip: &'static str,
    pub shortcut: Option<&'static str>,
    pub control_scope: &'static str,
    pub modal: bool,
    pub allow_left: bool,
    pub group: Group,
    pub global: bool,
    /// Works on the one photo that is open: the library grid never holds it as a chosen fach (it acts on the active
    /// photo only, which reads like an action on the selection).
    pub photo_only: bool,
}

pub(crate) fn get(tool: ToolTab) -> ToolInfo {
    use ToolTab::*;
    let (title, icon, tip, shortcut, control_scope, modal, allow_left) = match tool {
        Info => ("INFO", lr::Icon::Info, "Info: Metadaten, Stichwörter, Bewertung", Some("tab_info"), "other", false, true),
        Edit => ("BEARBEITEN", lr::Icon::Sliders, "Bearbeiten", Some("tab_edit"), "edit", false, true),
        FilmLook => ("Look", lr::Icon::Film, "Look", None, "other", false, true),
        Crop => ("Freistellen", lr::Icon::Crop, "Freistellen & Ausrichten", Some("crop"), "other", true, false),
        Masks => ("MASKEN", lr::Icon::Mask, "Masken: lokale Korrekturen", None, "masks", true, false),
        Retouch => ("RETUSCHE", lr::Icon::Bandaids, "Retusche: Heilen, Klonen, rote Augen, Objekte entfernen", Some(crate::shortcuts::RETOUCH), "retouch", true, false),
        // "Verlauf" is also the gradient of the masks: the title has its own key for the other languages (`german_or`)
        History => ("VERLAUF", lr::Icon::ClockCounterClockwise, "Verlauf: Änderungen, Importe, Exporte", None, "other", false, true),
        // no key: M is the measuring field (`sensor_field`), which is not what a click on this point does
        Sensor => ("SENSOR", lr::Icon::Aperture, "Sensor-Ansicht", None, "other", true, false),
        Versions => ("VERSIONEN", lr::Icon::Stack, "Versionen: virtuelle Kopien", None, "other", false, true),
        Merge => ("ZUSAMMENFÜGEN", lr::Icon::Images, "Zusammenfügen: Quelle malen, Bewegung", None, "other", true, false),
        Order => ("ORDNEN", lr::Icon::ListNumbers, "Ordnen: Kapitel, Beiseite, Erzählband", None, "other", true, false),
        Activity => ("Aktivität", lr::Icon::Pulse, "Aktivitäten", Some("activities"), "other", false, true),
    };
    let group = if matches!(tool, Activity) { Group::Tasks } else { Group::Trays };
    let global = matches!(tool, FilmLook | History | Activity);
    let photo_only = matches!(tool, FilmLook);
    ToolInfo { title, icon, tip, shortcut, control_scope, modal, allow_left, group, global, photo_only }
}

pub(crate) fn tooltip(tool: ToolTab) -> String {
    let info = get(tool);
    match info.shortcut {
        Some(key) => lr::with_shortcut(info.tip, key),
        None => crate::tr(info.tip).to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn left_order_holds_every_tool_once() {
        for tool in ALL { assert_eq!(LEFT_ORDER.iter().filter(|t| **t == tool).count(), 1, "{tool:?}"); }
        assert_eq!(left_rank(ToolTab::FilmLook), 0);
        assert!(left_rank(ToolTab::History) < left_rank(ToolTab::Activity));
        assert!(LEFT_ORDER.iter().filter(|t| get(**t).group == Group::Tasks).all(|t| left_rank(*t) == LEFT_ORDER.len() - 1));
    }

    #[test]
    fn modal_tools_are_not_allowed_on_the_left() {
        for tool in [ToolTab::Crop, ToolTab::Masks, ToolTab::Retouch, ToolTab::Sensor, ToolTab::Merge] {
            let info = get(tool);
            assert!(info.modal && !info.allow_left);
        }
        for tool in [ToolTab::Info, ToolTab::Edit, ToolTab::FilmLook, ToolTab::History, ToolTab::Versions] {
            let info = get(tool);
            assert!(!info.modal && info.allow_left);
        }
    }
}
