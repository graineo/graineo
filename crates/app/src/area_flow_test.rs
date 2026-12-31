//! The ways between the areas in the whole `App`: which command works
//! where, who holds the selection, what stays standing when the photo changes. Needs `GRAINEO_DATA_DIR`; the photos
//! are small generated PNGs in a folder of the test run.

use super::*;
use crate::area_nav::Area;
use crate::command_area::{policy, Policy};
use crate::menu::Cmd;
use eframe::App as _;

struct Rig {
    ctx: egui::Context,
    a: App,
    clock: f64,
}

impl Rig {
    /// An app with a folder of `n` photos open in the grid (all listed, none loaded).
    fn new(n: usize, tag: &str) -> (Rig, std::sync::MutexGuard<'static, ()>) {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let folder = sysdirs::temp_dir().join(format!("graineo-area-flow-{tag}-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&folder).unwrap();
        for i in 0..n {
            image::RgbImage::from_fn(600, 400, |x, y| image::Rgb([(x / 3) as u8, (y / 2) as u8, 40 + 30 * i as u8])).save(folder.join(format!("p{i}.png"))).unwrap();
        }
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let lock = crate::ui_test::app_lock();
        let mut a = App::new(&cc);
        a.open_folder_inner(folder);
        let mut rig = Rig { ctx, a, clock: 10.0 };
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while rig.a.entries.len() < n {
            rig.a.handle_results(&rig.ctx);
            rig.a.schedule(0.0);
            assert!(sysdirs::clock::Instant::now() < deadline, "photos listed");
            sysdirs::thread::sleep(std::time::Duration::from_millis(10));
        }
        rig.frame();
        (rig, lock)
    }

    fn frame(&mut self) {
        self.clock += 0.5;
        let mut input = egui::RawInput {
            time: Some(self.clock),
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1000.0))),
            ..Default::default()
        };
        self.a.raw_input_hook(&self.ctx, &mut input);
        let a = &mut self.a;
        let _ = crate::ui_test::run(&self.ctx, input, |ui| a.ui(ui, &mut eframe::Frame::_new_kittest()));
    }

    /// Photo `i` open in the single view (waits until it is shown).
    fn open(&mut self, i: usize) {
        if self.a.in_grid() {
            self.a.to_single_image();
        }
        self.a.select(i, false);
        let deadline = sysdirs::clock::Instant::now() + crate::ui_test::WAIT;
        while self.a.current.as_ref().is_none_or(|c| c.index != i || c.texture.is_none()) || self.a.loading.is_some() {
            self.a.handle_results(&self.ctx);
            self.a.schedule(0.0);
            assert!(sysdirs::clock::Instant::now() < deadline, "photo {i} shown");
            sysdirs::thread::sleep(std::time::Duration::from_millis(10));
            self.frame();
        }
    }

    /// What a command in a hidden area must not change.
    fn hidden_state(&self) -> (u8, bool, bool, Vec<bool>, Vec<i64>) {
        let mut sel = self.a.lib.selection();
        sel.sort();
        (self.a.tab as u8, self.a.darkroom.active, self.a.print_room.open, self.a.entries.iter().map(|e| e.selected).collect(), sel)
    }
}

/// Commands that open system dialogs, a browser, the Finder or the network: left out of the runs of every command.
fn runnable(cmd: Cmd) -> bool {
    use Cmd::*;
    !matches!(
        cmd,
        Quit | OpenFolder | OpenRecent(_) | Lightroom | CaptureOne | Import | Support | ReportBug | PerfReport | ShowLogs | ShowInFinder
            | ShowInLibrary | CheckUpdates | CopyPhoto | Slideshow | ClearBrowserData | Export
    )
}

/// The darkroom is the area as long as it is wanted – not only while a photo happens to be loaded.
#[test]
fn the_darkroom_stays_the_area_while_the_photo_loads() {
    let (mut r, _lock) = Rig::new(2, "f1");
    r.open(0);
    assert!(r.a.switch_area(Area::Darkroom));
    r.frame();
    assert_eq!(r.a.current_area(), Area::Darkroom);
    // the next photo is being loaded: `current` is gone, the area is not
    r.a.current = None;
    r.a.loading = Some(1);
    for _ in 0..3 {
        r.frame();
        assert_eq!(r.a.current_area(), Area::Darkroom, "while loading");
    }
    // a photo that cannot be developed (JPEG, offline): the same
    r.a.loading = None;
    r.a.not_developable = Some(1);
    r.frame();
    assert_eq!(r.a.current_area(), Area::Darkroom, "not developable");
    // and the way out still works
    assert!(r.a.show_photos(false));
    assert!(!r.a.darkroom.active && r.a.in_grid());
}

/// The rail rule (`rail_rules`) carried out by the whole `App`: every click lands in the state the pure function names,
/// the area stays marked, and the way back into Photos keeps the left fach of its surface (Look chosen in the single
/// image comes back after a visit to the darkroom).
#[test]
fn rail_clicks_land_where_the_rule_says() {
    use crate::rail_rules::{rail_click, rail_state, Point};
    use crate::workspace::ToolTab;
    let (mut r, _lock) = Rig::new(2, "rail");
    r.open(0);
    r.frame();
    let points = [Point::Area(Area::Photos), Point::Area(Area::Darkroom), Point::Area(Area::Print), Point::Tool(ToolTab::FilmLook), Point::Tool(ToolTab::History)];
    // a fixed walk through every point twice from each state it reaches, so that the matrix is covered by the walk
    for round in 0..3 {
        for (i, p) in points.iter().enumerate().cycle().skip(round).take(15) {
            let from = r.a.rail_snapshot();
            let photos_tool = |single: bool| r.a.placement.view(if single { crate::tool_placement::View::Develop } else { crate::tool_placement::View::Library }).left_tool();
            let want = rail_click(from, &photos_tool, *p);
            r.a.rail_press(*p);
            r.frame();
            let got = r.a.rail_snapshot();
            // the grid refuses the look and Print without a photo is not reached from here: only the open photo walks
            assert_eq!((got.area, got.tool, got.open), (want.area, want.tool, want.open), "{from:?} + {p:?} (step {i})");
            let m = rail_state(got); assert_eq!(m.area.is_some() as u8 + m.tool.is_some() as u8, 1);
        }
    }
    // Look in the single image, then the darkroom, then Photos: the Look is still the fach
    r.a.show_photos(true);
    r.a.rail_press(Point::Tool(ToolTab::FilmLook));
    if r.a.rail_snapshot().tool != Some(ToolTab::FilmLook) { r.a.rail_press(Point::Tool(ToolTab::FilmLook)); }
    r.a.rail_press(Point::Area(Area::Darkroom));
    assert_eq!(r.a.current_area(), Area::Darkroom);
    r.a.rail_press(Point::Area(Area::Photos));
    let s = r.a.rail_snapshot();
    assert_eq!((s.area, s.single, s.tool, s.open), (Area::Photos, true, Some(ToolTab::FilmLook), true));
    // from the darkroom the look leads back to the single image
    r.a.rail_press(Point::Area(Area::Darkroom));
    r.a.rail_press(Point::Tool(ToolTab::FilmLook));
    let s = r.a.rail_snapshot();
    assert_eq!((s.area, s.single, s.tool, s.open), (Area::Photos, true, Some(ToolTab::FilmLook), true));
}

/// A command that cannot be seen in the area shown changes nothing there, whatever the area.
#[test]
fn blocked_commands_change_no_hidden_state() {
    let (mut r, _lock) = Rig::new(3, "f2");
    r.open(0);
    for area in [Area::Print, Area::Darkroom] {
        assert!(r.a.switch_area(area));
        r.frame();
        for cmd in crate::menu::all_commands().into_iter().filter(|c| runnable(*c) && policy(area, *c) == Policy::Blocked) {
            let before = r.hidden_state();
            let ctx = r.ctx.clone();
            r.a.run_cmd(cmd, &ctx);
            r.frame();
            assert_eq!(r.a.current_area(), area, "{area:?} {cmd:?} stays");
            assert_eq!(r.hidden_state(), before, "{area:?} {cmd:?}");
        }
        r.a.show_photos(true);
        r.frame();
    }
}

/// A library dialog asked for from Print or the darkroom brings the grid first (all clean-up steps of
/// `show_photos`), so it is seen – never a `tab` set by hand underneath.
#[test]
fn library_commands_leave_for_the_grid_cleanly() {
    let (mut r, _lock) = Rig::new(2, "f3");
    for area in [Area::Print, Area::Darkroom] {
        r.open(0);
        assert!(r.a.switch_area(area));
        r.frame();
        let ctx = r.ctx.clone();
        r.a.run_cmd(Cmd::ArrangeKeywords, &ctx);
        r.frame();
        assert_eq!(r.a.current_area(), Area::Photos, "{area:?}");
        assert!(r.a.in_grid() && !r.a.darkroom.active && !r.a.print_room.open, "{area:?}");
        // the dialog is a modal: while it is open no command reaches the app (key_scope.rs), so close it as the
        // user would before the next round
        assert!(r.a.lib.close_arrange(), "{area:?}: the dialog was opened");
        r.frame();
    }
    // from the single image too: the funnel and the keyword dialog go through `show_photos`
    r.open(1);
    let ctx = r.ctx.clone();
    r.a.run_cmd(Cmd::ArrangeKeywords, &ctx);
    r.frame();
    assert!(r.a.in_grid());
}

/// `tab` is written only where the area logic lives (workspace.rs, the placement of a view, test hooks).
#[test]
fn tab_is_not_written_around_the_area_logic() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let allowed = ["workspace.rs", "tool_placement.rs", "darkroom.rs", "left_host.rs"];
    for entry in std::fs::read_dir(&dir).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.ends_with(".rs") || name.ends_with("_test.rs") || allowed.contains(&name.as_str()) {
            continue;
        }
        let text = std::fs::read_to_string(entry.path()).unwrap();
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            // start hooks (`app.tab = …`) and Sensor/Develop switches of main.rs are the tool logic's own
            if code.contains("self.tab = Tab::Library") || code.contains("self.tab = crate::Tab::Library") {
                panic!("{name}:{}: `tab = Library` by hand – use `show_photos(false)`", n + 1);
            }
        }
    }
}

/// One holder per area. A selection made in the grid moves into the strip once; what the strip then selects (or
/// deselects) is what Select All, Print and the actions see – the grid's old selection is not added to it.
#[test]
fn the_selection_has_one_holder_per_area() {
    let (mut r, _lock) = Rig::new(4, "f5");
    let ids: Vec<i64> = r.a.entries.iter().map(|e| e.image).collect();
    r.a.lib.set_selection(ids[0], &[ids[0], ids[1]]);
    assert_eq!(r.a.chosen_entries().len(), 2, "grid: the library's selection");
    r.open(0);
    assert_eq!(r.a.chosen_entries(), vec![0, 1], "adopted by the strip");
    // a plain click in the strip chooses that photo alone – the grid's old two are gone from the picture
    let vis = r.a.visible();
    r.a.click_entry(2, &vis, false, false);
    assert!(r.a.chosen_entries().is_empty(), "no marks after a plain click");
    assert_eq!(r.a.selection(), vec![2], "the action targets: the open photo only");
    // Print takes exactly that
    assert!(r.a.switch_area(Area::Print));
    r.frame();
    assert_eq!(r.a.selection(), vec![2], "one photo: the print room's main photo, no marks");
    // ⌘A in Print: all photos of the view; the selection reaches the grid as one
    let ctx = r.ctx.clone();
    r.a.run_cmd(Cmd::SelectAll, &ctx);
    assert_eq!(r.a.chosen_entries().len(), 4);
    assert!(r.a.show_photos(false));
    assert!(r.a.entries.iter().all(|e| !e.selected), "the strip's marks end with the strip");
    // Select All in the single view marks the strip
    r.open(0);
    r.a.run_cmd(Cmd::SelectNone, &ctx);
    r.a.run_cmd(Cmd::SelectAll, &ctx);
    assert_eq!(r.a.chosen_entries().len(), 4);
}

/// "Markierte auswählen" takes the picked photos of the view and drops every other; without any it changes nothing.
#[test]
fn select_picked_takes_the_flagged_ones_only() {
    let (mut r, _lock) = Rig::new(4, "picked");
    let ctx = r.ctx.clone();
    let ids: Vec<i64> = r.a.entries.iter().map(|e| e.image).collect();
    r.a.lib.set_selection(ids[0], &[ids[0]]);
    assert!(!r.a.shows_picked());
    let before = r.a.lib.selection();
    r.a.run_cmd(Cmd::SelectPicked, &ctx);
    assert_eq!(r.a.lib.selection(), before);
    r.a.lib.rate_images(&[ids[1], ids[3]], None, Some(1), None);
    r.a.lib.rate_images(&[ids[2]], None, Some(-1), None);
    assert!(r.a.shows_picked());
    r.a.run_cmd(Cmd::SelectPicked, &ctx);
    let mut chosen = r.a.lib.selection();
    chosen.sort_unstable();
    let mut picked = vec![ids[1], ids[3]];
    picked.sort_unstable();
    assert_eq!(chosen, picked);
    assert_eq!(policy(Area::Print, Cmd::SelectPicked), Policy::Blocked);
}

/// ⌘Z in Print does nothing (nothing visible there to undo).
#[test]
fn undo_in_print_is_refused() {
    assert_eq!(policy(Area::Print, Cmd::Undo), Policy::Blocked);
    assert_eq!(policy(Area::Print, Cmd::Redo), Policy::Blocked);
    assert_eq!(policy(Area::Darkroom, Cmd::Undo), Policy::Run);
}

/// Seeded sequences of real actions with the invariants of the areas: the hidden flags agree with the area, a command
/// the table blocks changes nothing, the selection has one holder.
#[test]
fn random_sequences_keep_the_invariants() {
    let (mut r, _lock) = Rig::new(4, "fuzz");
    r.open(0);
    let cmds: Vec<Cmd> = crate::menu::all_commands().into_iter().filter(|c| runnable(*c)).collect();
    for seed in 1..=4u64 {
        let mut rng = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = move |n: usize| {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng % n as u64) as usize
        };
        let mut trail: Vec<String> = Vec::new();
        for step in 0..40 {
            let before_area = r.a.current_area();
            let mut blocked = false;
            let what = match next(7) {
                0 => { r.a.switch_area(Area::Photos); "area photos".to_string() }
                1 => { r.a.switch_area(Area::Darkroom); "area darkroom".to_string() }
                2 => { r.a.switch_area(Area::Print); "area print".to_string() }
                3 => { let s = next(2) == 0; r.a.show_photos(s); format!("show_photos {s}") }
                4 => {
                    let i = next(4);
                    if !r.a.in_grid() && r.a.entries.get(i).is_some() {
                        let vis = r.a.visible();
                        let (cmd, shift) = (next(2) == 0, next(2) == 0);
                        r.a.click_entry(i, &vis, cmd, shift);
                    }
                    format!("click strip {i}")
                }
                _ => {
                    let cmd = cmds[next(cmds.len())];
                    blocked = policy(before_area, cmd) == Policy::Blocked;
                    let snapshot = r.hidden_state();
                    let ctx = r.ctx.clone();
                    r.a.run_cmd(cmd, &ctx);
                    if blocked {
                        assert_eq!(r.hidden_state(), snapshot, "seed {seed} step {step}: blocked {cmd:?} in {before_area:?}; trail {trail:?}");
                    }
                    format!("cmd {cmd:?}")
                }
            };
            trail.push(what);
            r.frame();
            let area = r.a.current_area();
            let ctx_msg = format!("seed {seed} step {step} area {area:?}; trail {trail:?}");
            // the darkroom flag only ever stands with the single image (also under Print)
            assert!(!r.a.darkroom.active || r.a.tab == Tab::Develop, "darkroom flag without Develop: {ctx_msg}");
            // Print over the darkroom exactly when the darkroom flag stands
            if let Some(under) = r.a.area_under_print() {
                assert_eq!(under == Area::Darkroom, r.a.darkroom.active, "{ctx_msg}");
            } else {
                assert_eq!(r.a.print_room.open, false, "{ctx_msg}");
            }
            // one area: exactly the one the derived function names
            assert_eq!(area == Area::Print, r.a.print_room.open, "{ctx_msg}");
            assert_eq!(area == Area::Darkroom, !r.a.print_room.open && r.a.darkroom_active(), "{ctx_msg}");
            // one holder: in the grid the strip's marks are empty
            if area == Area::Photos && r.a.in_grid() {
                assert!(r.a.entries.iter().all(|e| !e.selected), "strip marks in the grid: {ctx_msg}");
            }
            // the entries chosen are inside the list
            assert!(r.a.chosen_entries().iter().all(|&i| i < r.a.entries.len()), "{ctx_msg}");
            // every command has an answer for the area shown
            for cmd in &cmds {
                let _ = policy(area, *cmd);
            }
        }
        // back to a known place for the next seed
        r.a.show_photos(true);
        r.frame();
        r.open(0);
    }
}
