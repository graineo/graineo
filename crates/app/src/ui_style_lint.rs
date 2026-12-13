//! Source lint (unit test): controls of the app come from `lr.rs` – sliders, switches, check boxes, drop-down lists
//! and round switch drawings of egui or by hand elsewhere are reported, so a foreign control never comes back
//! unnoticed (1.7 polish: an egui slider with a number field in the settings, a round blue switch). Exceptions are
//! listed with their reason.

use std::path::Path;

/// (file, pattern, reason): allowed occurrences outside `lr.rs`.
const ALLOWED: &[(&str, &str, &str)] = &[
    // compact size and position tracks without a name or value, drawn through lr::slider_add (the track of the app)
    ("main.rs", "egui::Slider::new", "thumbnail size of the grid footer, lr::slider_add track"),
    ("darkroom_recipes.rs", "egui::Slider::new", "card size of the recipe grid, lr::slider_add track"),
    ("people_ui.rs", "egui::Slider::new", "tile size of the people view, lr::slider_add track"),
    ("video_ui.rs", "egui::Slider::new", "playback position of a video, lr::slider_add track"),
    ("ui_style_lint.rs", "", "this lint names the patterns"),
];

/// Patterns that must not appear outside `lr.rs` (and the allowed list).
const FORBIDDEN: &[&str] = &["egui::Slider::new", "ui.checkbox(", "egui::Checkbox", "toggle_value(", "egui::ComboBox::"];

/// A pill drawn by hand (round switch): a rectangle whose corner radius is half its height.
fn round_pill(line: &str) -> bool {
    let l = line.replace(' ', "");
    (l.contains("rect_filled(") || l.contains("rect(")) && (l.contains("height()/2.0") || l.contains("height()*0.5")) && l.contains("switch")
}

#[test]
fn controls_come_from_lr() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    let mut stack = vec![dir.clone()];
    while let Some(d) = stack.pop() {
        for e in sysdirs::vfs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            if p.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            let name = p.strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/");
            if name == "lr.rs" || name == "ui_style_lint.rs" {
                continue;
            }
            let text = sysdirs::vfs::read_to_string(&p).unwrap();
            for (n, line) in text.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                for pat in FORBIDDEN {
                    if code.contains(pat) && !ALLOWED.iter().any(|(f, a, _)| *f == name && *a == *pat) {
                        found.push(format!("{name}:{}: {pat}", n + 1));
                    }
                }
                if round_pill(code) {
                    found.push(format!("{name}:{}: round switch drawn by hand (use lr::switch)", n + 1));
                }
            }
        }
    }
    assert!(found.is_empty(), "controls outside lr.rs (use lr::slider*, lr::switch, lr::checkbox, lr::combo):\n{}", found.join("\n"));
}

#[test]
fn every_allowed_slider_uses_the_app_track() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for (file, pat, _) in ALLOWED.iter().filter(|(_, p, _)| *p == "egui::Slider::new") {
        let text = sysdirs::vfs::read_to_string(dir.join(file)).unwrap();
        for line in text.lines().filter(|l| l.contains(pat)) {
            assert!(line.contains("lr::slider_add"), "{file}: an allowed egui slider must go through lr::slider_add: {line}");
        }
    }
}

/// A label + segmented row built by hand (`field_label` and a segmented choice next to each other) is reported:
/// such rows go through `lr::labeled_segmented`, which puts the label above the segments when the panel is too
/// narrow for both side by side (user, 02.12.2026).
#[test]
fn labeled_segment_rows_come_from_lr() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    let mut stack = vec![dir.clone()];
    while let Some(d) = stack.pop() {
        for e in sysdirs::vfs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            if p.extension().is_none_or(|x| x != "rs") {
                continue;
            }
            let name = p.strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/");
            if name == "lr.rs" || name == "ui_style_lint.rs" {
                continue;
            }
            let text = sysdirs::vfs::read_to_string(&p).unwrap();
            let lines: Vec<&str> = text.lines().map(|l| l.split("//").next().unwrap_or("")).collect();
            for (n, line) in lines.iter().enumerate() {
                if !line.contains("field_label") {
                    continue;
                }
                let near = lines[n + 1..(n + 5).min(lines.len())].iter().any(|l| l.contains("lr::segmented"));
                if near {
                    found.push(format!("{name}:{}", n + 1));
                }
            }
        }
    }
    assert!(found.is_empty(), "label + segmented choice built by hand (use lr::labeled_segmented):\n{}", found.join("\n"));
}

/// Sections come from the one section API (`sections::Section`, step S7 of the section rebuild): the former functions
/// `lr::section*` and the hand-overs to "the next section with this title" (`head_action`, `head_auto*`,
/// `head_menu_extra*`, `head_menu_custom`) must not come back, anywhere – `lr.rs` included.
#[test]
fn sections_come_from_the_one_api() {
    const OLD: &[&str] = &[
        "section_reset(",
        "section_switch(",
        "section_local(",
        "section_open_now(",
        "section_reveal(",
        "head_action(",
        "head_auto(",
        "head_auto_tip(",
        "head_menu_extra(",
        "head_menu_extra_clicked(",
        "head_menu_custom(",
        "head_action_clicked(",
        "lr::section(",
        "fn section<",
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    let mut stack = vec![dir.clone()];
    while let Some(d) = stack.pop() {
        for e in sysdirs::vfs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            let name = p.strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/");
            if p.extension().is_none_or(|x| x != "rs") || name == "ui_style_lint.rs" {
                continue;
            }
            let text = sysdirs::vfs::read_to_string(&p).unwrap();
            for (n, line) in text.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                for pat in OLD {
                    if code.contains(pat) {
                        found.push(format!("{name}:{}: {pat}", n + 1));
                    }
                }
            }
        }
    }
    assert!(found.is_empty(), "sections outside the one API (use sections::Section::new(..)…show()):\n{}", found.join("\n"));
}

/// The section system keeps no depth counters of its own (one context stack, `sections::context`) and reads its test
/// hooks in one place (`sections::test_hooks`), 1.8.0 rebuild step S9.
#[test]
fn sections_use_one_context_and_one_place_for_test_hooks() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files: Vec<std::path::PathBuf> = ["section_dock.rs", "panel_zones.rs", "sticky.rs", "section_solo.rs"].iter().map(|f| src.join(f)).collect();
    for e in sysdirs::vfs::read_dir(src.join("sections")).unwrap().flatten() {
        if e.path().extension().is_some_and(|x| x == "rs") && e.file_name() != "test_hooks.rs" {
            files.push(e.path());
        }
    }
    let mut found = Vec::new();
    for p in files {
        let text = sysdirs::vfs::read_to_string(&p).unwrap();
        // tests may set the environment up as they like
        let text = text.split("#[cfg(test)]\nmod tests").next().unwrap_or("");
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            let depth = code.contains("depth += 1") || code.contains("depth: usize");
            let hook = code.contains("engine::env::var(\"GRAINEO_") || code.contains("engine::env::var_os(\"GRAINEO_");
            if depth || hook {
                found.push(format!("{}:{}: {}", p.file_name().unwrap().to_string_lossy(), n + 1, line.trim()));
            }
        }
    }
    assert!(found.is_empty(), "depth counters or test hooks read outside sections::context / sections::test_hooks:\n{}", found.join("\n"));
}
