//! Which menu command works in which area ("Befehl × Fläche"), one table next to [`crate::area_nav::refusal`].
//!
//! A command only acts where its effect can be seen: the area Print shows neither the grid nor the single image, the
//! darkroom has no crop tool. The table answers for every command and area:
//! - [`Policy::Run`]: the command works here;
//! - [`Policy::Leave`]: the command belongs to the library's grid (dialogs, stacks, collections): the window goes to
//!   the grid first (all clean-up steps of [`crate::App::show_photos`]), then the command runs there;
//! - [`Policy::Blocked`]: the command does nothing here, the menu shows it greyed.
//!
//! Pure functions, so the matrix is testable without a window; `run_cmd` asks first, the menus ask the same table.

use crate::area_nav::Area;
use crate::menu::Cmd;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Policy {
    Run,
    Leave,
    Blocked,
}

/// What `cmd` does while `area` has the middle.
pub(crate) fn policy(area: Area, cmd: Cmd) -> Policy {
    match area {
        Area::Photos => Policy::Run,
        Area::Print => in_print(cmd),
        Area::Darkroom => in_darkroom(cmd),
        Area::Merge => in_merge(cmd),
    }
}

/// Commands of the application as a whole (help, settings, window, the export window, display switches): they
/// work in every area, their windows are drawn in every area.
/// Not the lights: they dim the surroundings of the photo, which Print does not draw.
pub(crate) fn global(cmd: Cmd) -> bool {
    use Cmd::*;
    matches!(
        cmd,
        Settings | Quit | CheckUpdates | UiLarger | UiSmaller | UiReset | Shortcuts | ShowLogs | ReportBug | PerfReport | Support | About
            | ClearBrowserData | Activities | BackgroundPause | SecondWindow | SecondWindowHold | Export | Navigator | AutoAdvance | ProofFull | ProofSrgb | ProofP3
            | ProofAdobe | ProofProPhoto | ProofToggle | GamutWarning | ResetAllToolLayouts | ToolsAllRight | ClearRecent | CopyPhoto
            | ShowInFinder | WindowFullScreen
    )
}

/// Commands that change, select or remove photos (or take such a change back). A window above the app and a text
/// field keep them away from the photos behind (`key_scope::menu_route`).
pub(crate) fn changes_photos(cmd: Cmd) -> bool {
    use Cmd::*;
    matches!(
        cmd,
        VirtualCopy | MergeHdr | MergeFocus | RereadMetadata | StackReview | StackGroup | StackDissolve | StackCover | StackToggleAll | StackAcceptAll | DeleteRejected
            | TrashSelected | RemoveFromCollection | OrderFirst | OrderEarlier | OrderLater | OrderRowUp | OrderRowDown | OrderLast | OrderLift
            | OrderDrop | OrderChapter | OrderAside | OrderUnaside | Undo | Redo | CopySettings | PasteSettings | CopyMetadata | PasteMetadata | MetadataTemplates
            | TransferSettings | ResetSettings | AutoTone | ApplyToAll | Crop | RotateLeft | RotateRight | Pick | Reject | Unflag | SelectAll | SelectPicked
            | SelectNone | Slideshow
    )
}

/// Ways between the areas: they leave the current one through `show_photos` / `switch_area`, which clean up.
fn navigation(cmd: Cmd) -> bool {
    matches!(cmd, Cmd::Grid | Cmd::Loupe | Cmd::Develop | Cmd::Darkroom | Cmd::Print)
}

/// Dialogs and lists of the library: drawn only with the grid.
fn library_only(cmd: Cmd) -> bool {
    use Cmd::*;
    matches!(
        cmd,
        NewCollection | NewSmartCollection | NewCollectionSet | ManageImports | ArrangeKeywords | StackReview | StackGroup | StackDissolve | StackCover
            | JumpToSelection | ShowInLibrary | JumpBar | GroupHeads | StoryBand | OrderFirst | OrderEarlier | OrderLater | OrderRowUp | OrderRowDown | OrderLast | OrderLift | OrderDrop | OrderChapter | OrderAside | OrderUnaside
    )
}

fn in_print(cmd: Cmd) -> Policy {
    use Cmd::*;
    if global(cmd) || navigation(cmd) || matches!(cmd, SelectAll | SelectNone | ContactPrint) {
        return Policy::Run;
    }
    // windows that open over the library (the print room returns before they are drawn) and everything that is
    // listed with the grid: the grid comes first, then the command
    if library_only(cmd) || matches!(cmd, Import | Lightroom | CaptureOne | OpenFolder | OpenRecent(_) | StackToggleAll | StackAcceptAll) {
        return Policy::Leave;
    }
    // the rest acts on the photo or the filmstrip of Develop, which Print does not show (⌘Z included: nothing it
    // would undo is visible here)
    Policy::Blocked
}

fn in_darkroom(cmd: Cmd) -> Policy {
    use Cmd::*;
    if library_only(cmd) {
        return Policy::Leave;
    }
    // the crop tool, the tool tabs, the sensor view and the before/after layers belong to Develop; the darkroom has
    // its own comparison
    if matches!(cmd, Sensor | Crop | TabInfo | TabEdit | Before | Compare | CameraJpeg) {
        return Policy::Blocked;
    }
    Policy::Run
}

/// Looking into a merged photo: what changes its development or marks it belongs to Develop. ⌘Z and ⇧⌘Z are the area's
/// own (`merge_area.rs`).
fn in_merge(cmd: Cmd) -> Policy {
    use Cmd::*;
    if global(cmd) || navigation(cmd) || matches!(cmd, Undo | Redo | Panels | FullPreview | FullPreviewScreen | Lights | Loupe100 | Slideshow) {
        return Policy::Run;
    }
    if library_only(cmd) || matches!(cmd, Import | Lightroom | CaptureOne | OpenFolder | OpenRecent(_) | StackToggleAll | StackAcceptAll) {
        return Policy::Leave;
    }
    Policy::Blocked
}

/// The current area for the menus (they are built before the app state is at hand): published once per frame.
static AREA: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub(crate) fn publish(area: Area) {
    AREA.store(Area::ALL.iter().position(|a| *a == area).unwrap_or(0) as u8, std::sync::atomic::Ordering::Relaxed);
}

/// Does the view show a photo flagged as picked ("Markierte auswählen")? Published with the area.
static PICKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn publish_picked(any: bool) {
    PICKED.store(any, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn picked() -> bool {
    PICKED.load(std::sync::atomic::Ordering::Relaxed)
}

pub(crate) fn published() -> Area {
    Area::ALL[(AREA.load(std::sync::atomic::Ordering::Relaxed) as usize).min(Area::ALL.len() - 1)]
}

/// Is `cmd` greyed in the menu now (it would do nothing in the area shown)?
pub(crate) fn greyed(cmd: Cmd) -> bool {
    policy(published(), cmd) == Policy::Blocked || (cmd == Cmd::SelectPicked && !picked())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photos_runs_everything() {
        for cmd in crate::menu::all_commands() {
            assert_eq!(policy(Area::Photos, cmd), Policy::Run, "{cmd:?}");
        }
    }

    /// The three kinds of commands, spelled out: nothing in Print may touch the hidden grid or single image.
    #[test]
    fn print_only_runs_what_it_shows() {
        use Cmd::*;
        for cmd in [Undo, Redo, Crop, Compare, Before, Clipping, Loupe100, AutoTone, ResetSettings, PasteSettings, RotateLeft, Pick, Sensor, TabEdit, Slideshow, Panels, FullPreview, FullPreviewScreen, Lights] {
            assert_eq!(policy(Area::Print, cmd), Policy::Blocked, "{cmd:?}");
        }
        for cmd in [ArrangeKeywords, NewCollection, StackGroup, StackDissolve, StackCover, StackReview, Import, OpenFolder] {
            assert_eq!(policy(Area::Print, cmd), Policy::Leave, "{cmd:?}");
        }
        for cmd in [Export, SelectAll, SelectNone, Grid, Develop, Darkroom, Print, Settings, Quit] {
            assert_eq!(policy(Area::Print, cmd), Policy::Run, "{cmd:?}");
        }
    }

    #[test]
    fn darkroom_sends_library_things_to_the_grid_and_blocks_develop_tools() {
        use Cmd::*;
        for cmd in [ArrangeKeywords, NewCollection, StackGroup, JumpToSelection] {
            assert_eq!(policy(Area::Darkroom, cmd), Policy::Leave, "{cmd:?}");
        }
        for cmd in [Sensor, Crop, TabInfo, Before] {
            assert_eq!(policy(Area::Darkroom, cmd), Policy::Blocked, "{cmd:?}");
        }
        for cmd in [Undo, Redo, SelectAll, Export, Print, Grid, RotateLeft] {
            assert_eq!(policy(Area::Darkroom, cmd), Policy::Run, "{cmd:?}");
        }
    }

    #[test]
    fn the_merge_area_blocks_what_changes_the_photo() {
        use Cmd::*;
        for cmd in [Crop, AutoTone, PasteSettings, ResetSettings, RotateLeft, Pick, Reject, Before, Compare, TabEdit, TabInfo, Sensor, VirtualCopy, TrashSelected] {
            assert_eq!(policy(Area::Merge, cmd), Policy::Blocked, "{cmd:?}");
        }
        for cmd in [Undo, Redo, FullPreview, Panels, Grid, Develop, Darkroom, Print, Export] {
            assert_eq!(policy(Area::Merge, cmd), Policy::Run, "{cmd:?}");
        }
        assert_eq!(policy(Area::Merge, StackGroup), Policy::Leave);
    }

    /// Every menu command has an answer in every area, and a published area greys exactly the blocked ones.
    #[test]
    fn menu_greying_follows_the_table() {
        for area in Area::ALL {
            publish(area);
            // ("Markierte auswählen" is greyed by the photos of the view as well)
            for cmd in crate::menu::all_commands().into_iter().filter(|c| *c != Cmd::SelectPicked) {
                assert_eq!(greyed(cmd), policy(area, cmd) == Policy::Blocked, "{area:?} {cmd:?}");
            }
        }
        publish(Area::Photos);
    }

    /// The commands of the whole application and the ways between areas are never blocked or sent away.
    #[test]
    fn global_commands_and_navigation_run_everywhere() {
        for area in Area::ALL {
            for cmd in crate::menu::all_commands() {
                if global(cmd) || navigation(cmd) {
                    assert_eq!(policy(area, cmd), Policy::Run, "{area:?} {cmd:?}");
                }
            }
        }
    }
}
