//! Text-only look selector for the Edit panel.

use super::{look_card, look_groups_for, Choice, Entry, Group};
use crate::{lr, App, Settings};
use eframe::egui;

fn groups(app: &mut App, settings: &Settings) -> Vec<Group> {
    let Some(c) = app.current.as_ref() else { return Vec::new() };
    let facts = c.loaded.facts.clone();
    let camera_mode = c.loaded.camera_mode.clone();
    let modes = c.loaded.cal.modes.clone();
    let mut camera_and_profiles = look_groups_for(settings, facts.as_ref(), &camera_mode, &modes, c.loaded.cal.is_classic());
    let camera_end = camera_and_profiles.iter().take_while(|g| !g.package).count();
    let profiles = camera_and_profiles.split_off(camera_end);
    let mut colour = Vec::new();
    let mut mono = Vec::new();
    // the film looks need the film simulation, which the browser does not offer (`film_available`)
    let film_looks = develop::film::film_available();
    for (i, p) in app.darkroom.recipes.built_in().iter().enumerate().filter(|_| film_looks) {
        let film = p.film_recipe();
        let is_mono = develop::film::stock(&film.stock).is_some_and(|s| s.monochrome);
        let entry = Entry { key: format!("recipe:built-in:{i}"), name: crate::tr(&p.name).to_string(), choice: Choice::Recipe(film, Some(develop::settings::LookOrigin { name: p.name.clone(), built_in: true })), available: true };
        if is_mono { mono.push(entry); } else { colour.push(entry); }
    }
    let own = app.presets.iter().enumerate().filter(|(_, p)| film_looks && p.scope == crate::presets::Scope::Film).map(|(i, p)| Entry {
        key: format!("recipe:own:{i}"), name: p.name.clone(), choice: Choice::Recipe(p.film_recipe(), Some(develop::settings::LookOrigin { name: p.name.clone(), built_in: false })), available: true,
    }).collect::<Vec<_>>();
    for (title, entries) in [(crate::tr("Filmlooks Farbe"), colour), (crate::tr("Filmlooks S/W"), mono), (crate::tr("Eigene Looks"), own)] {
        if !entries.is_empty() { camera_and_profiles.push(Group { name: title.into(), entries, package: false }); }
    }
    camera_and_profiles.extend(profiles);
    // the row of the recipe the film came from says "geändert" while the film differs from it (the rule of the fach ABZUG)
    let recipes: Vec<(develop::settings::LookOrigin, develop::film::FilmSettings)> = camera_and_profiles.iter().flat_map(|g| &g.entries).filter_map(|e| match &e.choice {
        Choice::Recipe(f, Some(o)) => Some((o.clone(), f.clone())),
        _ => None,
    }).collect();
    if let Some(changed) = crate::darkroom_layout::changed_of(&settings.film, settings.look_origin.as_ref(), &recipes) {
        for e in camera_and_profiles.iter_mut().flat_map(|g| g.entries.iter_mut()) {
            if matches!(&e.choice, Choice::Recipe(_, Some(o)) if *o == changed) {
                e.name = format!("{} · {}", e.name, crate::tr("geändert"));
            }
        }
    }
    let (key, name, _) = if settings.film.is_active() { super::film_card(settings) } else { look_card(settings, facts.as_ref(), &camera_mode) };
    if !camera_and_profiles.iter().flat_map(|g| &g.entries).any(|e| selected(e, settings, &key)) {
        let choice = if settings.film.is_active() {
            Choice::Recipe(settings.film.clone(), settings.look_origin.clone())
        } else if facts.is_some() {
            settings.raw.camera_profile.clone().map(Choice::CameraProfile).unwrap_or_else(|| Choice::Look(settings.raw.look.clone()))
        } else if settings.monochrome {
            Choice::SigmaMono
        } else if settings.variant == develop::RenderVariant::Foveon2003 {
            Choice::Foveon2003 { classic: c.loaded.cal.is_classic() }
        } else {
            Choice::Sigma(settings.color_mode.clone().unwrap_or_default())
        };
        camera_and_profiles.insert(0, Group { name: crate::tr("Aktuell").into(), entries: vec![Entry { key, name, choice, available: true }], package: false });
    }
    camera_and_profiles
}

fn selected(entry: &Entry, settings: &Settings, current_key: &str) -> bool {
    match &entry.choice {
        Choice::Recipe(film, _) => settings.film.is_active() && settings.film == *film,
        _ => !settings.film.is_active() && entry.key == current_key,
    }
}

/// Move to an enabled row, including the final "all looks" row.
fn step(cursor: usize, delta: i32, enabled: &[bool]) -> usize {
    let mut next = cursor;
    for _ in 0..enabled.len() {
        next = (next as i32 + delta).rem_euclid(enabled.len() as i32) as usize;
        if enabled[next] { return next; }
    }
    cursor
}

fn popup_id() -> egui::Id { egui::Id::new("edit-look-dropdown") }

pub(crate) fn is_open(ctx: &egui::Context) -> bool {
    egui::Popup::is_id_open(ctx, popup_id())
}

pub(super) fn show(app: &mut App, ui: &mut egui::Ui, response: &egui::Response) {
    let Some(c) = app.current.as_ref() else { return };
    let index = c.index;
    let settings = app.entries[index].settings.clone();
    let current_key = look_card(&settings, c.loaded.facts.as_ref(), &c.loaded.camera_mode).0;
    let cursor_id = response.id.with("look-dropdown-cursor");
    if response.clicked() { ui.ctx().data_mut(|d| d.remove::<usize>(cursor_id)); }
    let test = test_hook(ui.ctx(), response.id);
    let mut chosen: Option<(String, Choice)> = None;
    let mut all = false;
    // row under the pointer: `Some(Some(look))` previews it, `Some(None)` the current look (pointer on the ticked row)
    let mut hover: Option<Option<Settings>> = None;
    egui::Popup::menu(response).id(popup_id()).show(|ui| {
        let groups = groups(app, &settings);
        let entries: Vec<&Entry> = groups.iter().flat_map(|g| &g.entries).collect();
        let mut enabled: Vec<bool> = entries.iter().map(|e| e.available).collect();
        enabled.push(true);
        let initial = entries.iter().position(|e| selected(e, &settings, &current_key)).unwrap_or(0);
        let mut cursor = ui.ctx().data(|d| d.get_temp::<usize>(cursor_id)).unwrap_or(initial).min(enabled.len() - 1);
        let up = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
        let down = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
        if up { cursor = step(cursor, -1, &enabled); }
        if down { cursor = step(cursor, 1, &enabled); }
        let enter = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        ui.ctx().data_mut(|d| d.insert_temp(cursor_id, cursor));
        let mut row = 0;
        egui::ScrollArea::vertical().max_height((ui.ctx().content_rect().height() - 100.0).max(120.0)).show(ui, |ui| {
            ui.set_min_width(220.0);
            for group in &groups {
                ui.label(egui::RichText::new(&group.name).small().color(lr::TEXT_DIM()));
                for entry in &group.entries {
                    let mark = if selected(entry, &settings, &current_key) { "✓ " } else { "   " };
                    let button = egui::Button::selectable(row == cursor, format!("{mark}{}", entry.name));
                    let r = ui.add_enabled(entry.available, button);
                    if row == cursor && (up || down) { r.scroll_to_me(None); }
                    if r.hovered() || test.as_deref() == Some(entry.name.as_str()) {
                        hover = Some(if selected(entry, &settings, &current_key) { None } else { Some(entry.choice.apply(&settings)) });
                    }
                    if r.clicked() || (row == cursor && enter && entry.available) {
                        if !selected(entry, &settings, &current_key) {
                            let mark = format!(" · {}", crate::tr("geändert"));
                            chosen = Some((entry.name.strip_suffix(&mark).unwrap_or(&entry.name).to_string(), entry.choice.clone()));
                        }
                        ui.close();
                    }
                    row += 1;
                }
            }
            ui.separator();
            let r = ui.add(egui::Button::selectable(row == cursor, crate::tr("Alle Looks anzeigen …")));
            if row == cursor && (up || down) { r.scroll_to_me(None); }
            if r.clicked() || (row == cursor && enter) { all = true; ui.close(); }
        });
    });
    hover_preview(app, ui, hover, is_open(ui.ctx()) && chosen.is_none() && !all);
    if let Some((name, choice)) = chosen {
        let mut next = choice.apply(&settings);
        if next != settings {
            crate::history::hint(index, crate::history::Hint::film(&name, !matches!(choice, Choice::Film(_) | Choice::Recipe(..))));
            app.note_recent_look(&name, &choice);
            rawdev::film_profiles::remember_reference(&mut next);
            app.entries[index].settings = next;
        }
    }
    if all { app.choose_tool(crate::workspace::ToolTab::FilmLook); }
}

/// Test hook `GRAINEO_LOOK_HOVER="<look name>@<s>;close@<s>"` (only with `GRAINEO_DATA_DIR`): from the first second on
/// the look menu is open and this row counts as hovered; from `close` on the menu is closed again. Returns the name.
fn test_hook(ctx: &egui::Context, anchor: egui::Id) -> Option<String> {
    static START: std::sync::OnceLock<sysdirs::clock::Instant> = std::sync::OnceLock::new();
    engine::env::var_os("GRAINEO_DATA_DIR")?;
    let spec = engine::env::var("GRAINEO_LOOK_HOVER").ok()?;
    let t = START.get_or_init(sysdirs::clock::Instant::now).elapsed().as_secs_f64();
    ctx.request_repaint_after(std::time::Duration::from_millis(200));
    let mut name = None;
    for part in spec.split(';') {
        let Some((k, at)) = part.rsplit_once('@') else { continue };
        let Ok(at) = at.trim().parse::<f64>() else { continue };
        if t < at { continue }
        if k.trim() == "close" { name = None; egui::Popup::close_id(ctx, popup_id()); } else { name = Some(k.trim().to_string()); }
    }
    if name.is_some() && !is_open(ctx) && !ctx.data(|d| d.get_temp::<bool>(anchor.with("hover-opened"))).unwrap_or(false) {
        ctx.data_mut(|d| d.insert_temp(anchor.with("hover-opened"), true));
        egui::Popup::open_id(ctx, popup_id());
    }
    name
}

/// Seconds the pointer must rest on a row before its look is rendered (fast sweeps through the list render nothing).
const HOVER_DWELL: f64 = 0.15;

/// The menu's hover preview of the image, through the same path as the tiles of the look panel (`Job::HoverRender`,
/// small and superseded, shown from `hover_preset`). `open`: the menu is still open; closing it ends the preview.
fn hover_preview(app: &mut App, ui: &egui::Ui, hover: Option<Option<Settings>>, open: bool) {
    let ctx = ui.ctx();
    let id = popup_id().with("hover");
    let (mut owns, mut pending): (bool, Option<(Settings, f64)>) = ctx.data(|d| d.get_temp(id)).unwrap_or((false, None));
    let now = ui.input(|i| i.time);
    match hover {
        _ if !open => {
            pending = None;
            if owns {
                app.end_hover();
                owns = false;
            }
        }
        Some(Some(h)) => {
            let since = match &pending { Some((p, t)) if *p == h => *t, _ => now };
            pending = Some((h.clone(), since));
            if now - since < HOVER_DWELL {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(HOVER_DWELL - (now - since) + 0.01));
            } else if app.hover_preset.as_ref() != Some(&h) && !app.derived_waits(&h) {
                if app.current.is_some() {
                    app.show_hover(h);
                    app.film_hover = true;
                    owns = true;
                }
            }
        }
        Some(None) => {
            pending = None;
            if owns {
                app.end_hover();
                owns = false;
            }
        }
        None => {}
    }
    ctx.data_mut(|d| d.insert_temp(id, (owns, pending)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_recipe_tracks_the_same_film_settings_as_the_panel() {
        let film = develop::film::FilmSettings { active: true, stock: "example".into(), ..Default::default() };
        let entry = Entry { key: "recipe".into(), name: "Example".into(), choice: Choice::Recipe(film.clone(), None), available: true };
        let base = Settings { exposure: 0.7, ..Default::default() };
        let applied = entry.choice.apply(&base);
        assert_eq!(applied.film, film);
        assert_eq!(applied.exposure, base.exposure);
        assert!(selected(&entry, &applied, ""));
        assert!(!selected(&entry, &base, ""));
    }

    #[test]
    fn keyboard_skips_disabled_rows_and_wraps() {
        let enabled = [true, false, true, true];
        assert_eq!(step(0, 1, &enabled), 2);
        assert_eq!(step(2, -1, &enabled), 0);
        assert_eq!(step(0, -1, &enabled), 3);
    }
}
