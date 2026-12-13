//! Test hook (own data folder only) `GRAINEO_SECTION_CYCLE="<start s>:<step s>"`: opens every section of the trays
//! drawn one after the other – from `start` seconds on, each for `step` seconds, the one before closed again – and
//! writes each step to stderr (`section-cycle <tray> <key> <n>/<count>`, at the end `section-cycle <tray> done`). A
//! run that goes through all steps shows that every section can be drawn open without a hang or a panic (QA after the
//! colour mixer froze the app when opened, 1.8.0-test.7).
//!
//! The sections of a tray are taken in the order shown the first time the tray is asked (`section_dock`), sections
//! in a zone of a side panel included. A tool's own sections (`sections::Section::local`, the groups of a mask) count as the
//! tray `local`, in the order they were drawn before the start.

use std::cell::RefCell;
use std::collections::HashMap;
use sysdirs::clock::Instant;

use eframe::egui;

struct Cycle {
    start: f64,
    step: f64,
    t0: Instant,
    /// per tray: its sections and the last step written
    trays: HashMap<String, (Vec<String>, Option<usize>)>,
    /// sections drawn before the start, per tray (the list of a tray without slots, `local`)
    seen: HashMap<String, Vec<String>>,
}

thread_local!(static CYCLE: RefCell<Option<Cycle>> = const { RefCell::new(None) });

fn spec() -> Option<(f64, f64)> {
    static S: std::sync::OnceLock<Option<(f64, f64)>> = std::sync::OnceLock::new();
    *S.get_or_init(|| {
        engine::env::var_os("GRAINEO_DATA_DIR")?;
        let v = engine::env::var("GRAINEO_SECTION_CYCLE").ok()?;
        let (a, b) = v.split_once(':')?;
        Some((a.trim().parse().ok()?, b.trim().parse::<f64>().ok()?.max(0.2)))
    })
}

/// Should section `key` of tray `panel` be open (`Some(true)`) or closed (`Some(false)`) now? `None`: the hook is off,
/// not started yet or done with this tray.
pub fn wants(ctx: &egui::Context, panel: &str, key: &str) -> Option<bool> {
    let (start, step) = spec()?;
    let shown = crate::sections::geometry::shown_order(panel);
    let zones: Vec<String> = crate::panel_zones::current()
        .map(|a| {
            [crate::panel_zones::Side::Left, crate::panel_zones::Side::Right]
                .iter()
                .flat_map(|s| a.side(*s).zones.iter().flat_map(|z| z.items.clone()).collect::<Vec<_>>())
                .filter_map(|i| i.strip_prefix(&format!("{panel}/")).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let r = CYCLE.with(|c| {
        let mut c = c.borrow_mut();
        let cy = c.get_or_insert_with(|| Cycle { start, step, t0: Instant::now(), trays: HashMap::new(), seen: HashMap::new() });
        let t = cy.t0.elapsed().as_secs_f64();
        if t < cy.start {
            let seen = cy.seen.entry(panel.to_string()).or_default();
            if !seen.iter().any(|k| k == key) {
                seen.push(key.to_string());
            }
            return None;
        }
        let seen = cy.seen.get(panel).cloned().unwrap_or_default();
        let n = ((t - cy.start) / cy.step) as usize;
        let entry = cy.trays.entry(panel.to_string()).or_insert_with(|| {
            let mut list = shown.clone();
            list.extend(zones.iter().filter(|k| !shown.contains(k)).cloned());
            if list.is_empty() {
                list = seen;
            }
            (list, None)
        });
        if entry.0.is_empty() {
            return None;
        }
        if entry.1 != Some(n) {
            entry.1 = Some(n);
            match entry.0.get(n) {
                Some(k) => eprintln!("section-cycle {panel} {k} {}/{}", n + 1, entry.0.len()),
                None if n == entry.0.len() => eprintln!("section-cycle {panel} done"),
                None => {}
            }
        }
        match entry.0.get(n) {
            Some(k) if k == key => Some(true),
            Some(_) if entry.0.iter().any(|k| k == key) => Some(false),
            _ => None,
        }
    });
    if r.is_some() {
        ctx.request_repaint();
    }
    r
}
