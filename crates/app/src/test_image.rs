//! Test hook: screenshots of the app's own window only, taken by the app itself
//! (egui `ViewportCommand::Screenshot`) – without simulating mouse/keyboard and without
//! screen recording permission.
//!
//! `GRAINEO_SCREENSHOT="a.png@6,b.png@12"`: save `a.png` after 6 s, `b.png` after 12 s.
//! `GRAINEO_QUIT=seconds`: quit the app afterwards.

use std::sync::Mutex;

use eframe::egui;

struct Snapshot {
    start: sysdirs::clock::Instant,
    tasks: Vec<(String, f64)>,
    waiting: Option<String>,
}

static STATE: Mutex<Option<Snapshot>> = Mutex::new(None);

pub fn step(ctx: &egui::Context) {
    record(ctx);
    dump_films();
    let Ok(spec) = engine::env::var("GRAINEO_SCREENSHOT") else {
        finish(ctx);
        return;
    };
    let mut g = STATE.lock().unwrap();
    let st = g.get_or_insert_with(|| Snapshot {
        start: sysdirs::clock::Instant::now(),
        tasks: spec.split(',').filter_map(|t| t.rsplit_once('@').and_then(|(p, s)| Some((p.trim().to_string(), s.trim().parse().ok()?)))).collect(),
        waiting: None,
    });
    let t = st.start.elapsed().as_secs_f64();
    if st.waiting.is_none() {
        if let Some(pos) = st.tasks.iter().position(|(_, s)| t >= *s) {
            let (p, _) = st.tasks.remove(pos);
            st.waiting = Some(p.clone());
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                let [w, h] = img.size;
                let rgba: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                if let Some(b) = image::RgbaImage::from_raw(w as u32, h as u32, rgba) {
                    match b.save(&p) {
                        Ok(()) => engine::log(&format!("testbild saved: {p} ({w}×{h})")),
                        Err(e) => engine::log(&format!("testbild {p}: {e}")),
                    }
                }
                crate::photo_display::capture_note(&p);
                if let Some(st) = STATE.lock().unwrap().as_mut() {
                    st.waiting = None;
                }
            })));
        }
    }
    if !st.tasks.is_empty() || st.waiting.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    drop(g);
    finish(ctx);
}

fn finish(ctx: &egui::Context) {
    static START: Mutex<Option<sysdirs::clock::Instant>> = Mutex::new(None);
    if let Some(s) = engine::env::var("GRAINEO_QUIT").ok().and_then(|v| v.parse::<f64>().ok()) {
        let first = START.lock().unwrap().is_none();
        let start = *START.lock().unwrap().get_or_insert_with(sysdirs::clock::Instant::now);
        if first {
            // macOS delivers no frames to a window that is fully covered (another window, a locked screen): the close
            // below would never run and the test run would hang. A thread ends the process 20 s after the due time
            // unless the normal close got there first.
            let limit = std::time::Duration::from_secs_f64(s.max(0.0) + 20.0);
            let _ = sysdirs::thread::Builder::new().name("quit-guard".into()).spawn(move || {
                sysdirs::thread::sleep(limit);
                engine::log("quit: no frame since the due time (window covered?) – ending the test run");
                crate::gpu_guard::end_card_work();
                std::process::exit(0);
            });
        }
        if start.elapsed().as_secs_f64() > s {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
}

/// Test hook: take a screenshot to `p` right away (e.g. from a test matrix).
pub fn add(ctx: &egui::Context, p: String) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
        let [w, h] = img.size;
        let rgba: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
        if let Some(b) = image::RgbaImage::from_raw(w as u32, h as u32, rgba) {
            match b.save(&p) {
                Ok(()) => engine::log(&format!("testbild saved: {p} ({w}×{h})")),
                Err(e) => engine::log(&format!("testbild {p}: {e}")),
            }
        }
    })));
}

/// Test hook `GRAINEO_KEYS="Space@6,Escape@9,cmd+U@12"` (only with `GRAINEO_DATA_DIR`): presses these keys (egui names,
/// optionally with `cmd+`/`shift+`/`alt+` prefixes) once each after the given seconds, as if typed – for screenshots of keyboard paths. Called before the keys
/// are evaluated in the frame.
pub fn keys(ctx: &egui::Context) {
    static KEYS: Mutex<Option<(sysdirs::clock::Instant, Vec<(egui::Key, egui::Modifiers, f64)>)>> = Mutex::new(None);
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return;
    }
    let Ok(spec) = engine::env::var("GRAINEO_KEYS") else { return };
    let mut g = KEYS.lock().unwrap();
    let (start, list) = g.get_or_insert_with(|| {
        let parse = |k: &str| {
            let mut m = egui::Modifiers::NONE;
            let mut name = k.trim();
            while let Some((pre, rest)) = name.split_once('+') {
                match pre.to_ascii_lowercase().as_str() {
                    "cmd" => m = m | egui::Modifiers::COMMAND,
                    "shift" => m = m | egui::Modifiers::SHIFT,
                    "alt" => m = m | egui::Modifiers::ALT,
                    _ => return None,
                }
                name = rest;
            }
            Some((egui::Key::from_name(name)?, m))
        };
        let list = spec.split(',').filter_map(|t| t.rsplit_once('@').and_then(|(k, s)| { let (key, m) = parse(k)?; Some((key, m, s.trim().parse().ok()?)) })).collect();
        (sysdirs::clock::Instant::now(), list)
    });
    let t = start.elapsed().as_secs_f64();
    while let Some(pos) = list.iter().position(|(_, _, s)| t >= *s) {
        let (key, modifiers, _) = list.remove(pos);
        engine::log(&format!("test keys: {modifiers:?} {key:?} after {t:.1} s"));
        ctx.input_mut(|i| {
            i.modifiers = modifiers;
            i.events.push(egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers });
        });
    }
    if !list.is_empty() {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

/// A file dropped by the test hook (`drop:`).
#[derive(Debug)]
struct TestDrop(std::path::PathBuf);

impl egui::DroppedFile for TestDrop {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
    #[cfg(not(target_family = "wasm"))]
    fn bytes(&self) -> Result<Vec<u8>, String> {
        sysdirs::vfs::read(&self.0).map_err(|e| e.to_string())
    }
    // egui's browser variant of the trait reads asynchronously; the test hooks do not run in a browser
    #[cfg(target_family = "wasm")]
    fn bytes_async(&self) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<u8>, String>> + '_>> {
        let r = sysdirs::vfs::read(&self.0).map_err(|e| e.to_string());
        Box::pin(std::future::ready(r))
    }
}

/// Test hook `GRAINEO_INPUT="focus:library-keyword-input@5,text:beach@6,key:Enter@7,click:820:400@8"` (only with
/// `GRAINEO_DATA_DIR`): real input events in the raw input (like typing and clicking, through every filter of the app):
/// `focus:<id>` focuses the text field with `egui::Id::unique(<id>)`, `text:` types text, `key:` presses a key (egui name, `shift+`/`alt+`/`cmd+` in front hold those),
/// `wheel:x:y:dy` turns the mouse wheel by dy points over (x, y), `wheel:x:y:n:<mods>` by n notches with modifiers (`none`, `cmd`, `shift`, `alt`, `ctrl`; `point` = trackpad), `rclick:x:y` right-clicks there (context menu), `mclick:x:y` middle-clicks there, `click:x:y` moves the pointer there and clicks (press, release in the next frame), `drag:x1:y1:x2:y2` presses at
/// (x1, y1), moves the pointer to (x2, y2) in ten steps (one per frame) and releases there, like dragging with the mouse.
/// `press:x:y`, `move:x:y` and `release:x:y` do single steps of it (for slow drags with pauses).
/// `mods:cmd`, `mods:shift`, `mods:alt`, `mods:cmd+shift` and `mods:none` hold or let go modifier keys (for ⌘/⇧/⌥-clicks,
/// frames and ⌥-drags).
/// `drop:<path>|<path>` drops files or folders on the window.
/// `keydown:<key>` and `keyup:<key>` press and let go of a key in separate steps (held keys, e.g. `keydown:Backtick`);
/// `blur:1` takes the focus from the window for one frame (as when another program comes to the front).
/// The window counts as active meanwhile. Coordinates are egui points (they go into the events unchanged); a
/// `GRAINEO_SCREENSHOT` image is in physical pixels. So: point = screenshot pixel ÷ scale factor, where the scale factor
/// is that of the display the window is on (`drawable W×H` ÷ `egui W×H pt` in the `window … layer … drawable` line of
/// trace.log): 2 on a Retina display, 1 on an external display at scale 1 (there the screenshot pixels are the points).
/// It depends only on the display, not on the photo or the zoom. Called from `raw_input_hook`.
pub fn input(ctx: &egui::Context, raw: &mut egui::RawInput) {
    /// start, scheduled entries, events still to send (one batch per frame)
    type Pending = (sysdirs::clock::Instant, Vec<(String, f64)>, std::collections::VecDeque<Vec<egui::Event>>);
    static INPUT: Mutex<Option<Pending>> = Mutex::new(None);
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return;
    }
    let Ok(spec) = engine::env::var("GRAINEO_INPUT") else { return };
    let mut g = INPUT.lock().unwrap();
    let (start, list, queued) = g.get_or_insert_with(|| {
        let list = spec.split(',').filter_map(|t| t.rsplit_once('@').and_then(|(k, s)| Some((k.trim().to_string(), s.trim().parse().ok()?)))).collect();
        (sysdirs::clock::Instant::now(), list, Default::default())
    });
    if let Some(events) = queued.pop_front() {
        raw.events.extend(events);
        // a press or drag in progress: no new entry in the same frame
        raw.focused = true;
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
        return;
    }
    // the test window counts as the active window even when another program is in front (text fields
    // only show their focus, and react like it, in the active window)
    raw.focused = true;
    let t = start.elapsed().as_secs_f64();
    // one event per frame, in order
    if let Some(pos) = list.iter().position(|(_, s)| t >= *s) {
        let (what, _) = list.remove(pos);
        engine::log(&format!("test input: {what} after {t:.1} s"));
        match what.split_once(':') {
            Some(("focus", id)) => ctx.memory_mut(|m| m.request_focus(egui::Id::unique(id))),
            // files dropped on the window, separated by "|" (as from the Finder)
            Some(("drop", paths)) => raw.dropped_files.extend(paths.split('|').map(|p| std::sync::Arc::new(TestDrop(p.into())) as egui::DroppedFileHandle)),
            // "␣" stands for a space (the list is trimmed)
            Some(("text", s)) => raw.events.push(egui::Event::Text(s.replace('␣', " "))),
            Some(("mods", m)) => {
                let (command, shift, alt) = (m.contains("cmd"), m.contains("shift"), m.contains("alt"));
                raw.events.push(egui::Event::ModifiersChanged(egui::Modifiers { shift, alt, mac_cmd: command && cfg!(target_os = "macos"), command, ..Default::default() }));
            }
            Some((kind @ ("keydown" | "keyup"), k)) => {
                if let Some(key) = egui::Key::from_name(k) {
                    raw.events.push(egui::Event::Key { key, physical_key: Some(key), pressed: kind == "keydown", repeat: false, modifiers: egui::Modifiers::NONE });
                }
            }
            Some(("blur", _)) => raw.focused = false,
            Some(("key", k)) => {
                // "shift+Tab", "cmd+shift+H": with ⌘/⇧ held for this key
                let mut k = k;
                let mut modifiers = egui::Modifiers::NONE;
                loop {
                    if let Some(rest) = k.strip_prefix("shift+") {
                        modifiers.shift = true;
                        k = rest;
                    } else if let Some(rest) = k.strip_prefix("alt+") {
                        modifiers.alt = true;
                        k = rest;
                    } else if let Some(rest) = k.strip_prefix("cmd+") {
                        modifiers.command = true;
                        modifiers.mac_cmd = cfg!(target_os = "macos");
                        k = rest;
                    } else {
                        break;
                    }
                }
                if let Some(key) = egui::Key::from_name(k) {
                    raw.events.push(egui::Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers });
                    raw.events.push(egui::Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers });
                }
            }
            Some(("click", xy)) => {
                if let Some((x, y)) = xy.split_once(':').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?))) {
                    let pos = egui::pos2(x, y);
                    raw.events.push(egui::Event::PointerMoved(pos));
                    raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
                    queued.push_back(vec![release(pos)]);
                }
            }
            // `wheel:x:y:dy` (three parts): a step of dy points; with a fourth part (`none`, `cmd`, `shift`, `point` …) the
            // arm below: a notched wheel (lines) with those modifiers (both existed as one arm each, the second was dead)
            Some(("wheel", spec)) if spec.split(':').count() == 3 => {
                // `wheel:x:y:dy`: the pointer to (x, y), then a wheel step of dy points (negative = scroll down)
                let v: Vec<f32> = spec.split(':').filter_map(|p| p.parse().ok()).collect();
                if let [x, y, dy] = v[..] {
                    let pos = egui::pos2(x, y);
                    raw.events.push(egui::Event::PointerMoved(pos));
                    raw.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, dy), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: egui::Modifiers::NONE });
                }
            }
            Some(("rclick", xy)) => {
                // right click (context menu): press now, release in the next frame
                if let Some((x, y)) = xy.split_once(':').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?))) {
                    let pos = egui::pos2(x, y);
                    raw.events.push(egui::Event::PointerMoved(pos));
                    raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed: true, modifiers: egui::Modifiers::NONE });
                    queued.push_back(vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed: false, modifiers: egui::Modifiers::NONE }]);
                }
            }
            Some(("mclick", xy)) => {
                // middle click: press now, release in the next frame
                if let Some((x, y)) = xy.split_once(':').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?))) {
                    let pos = egui::pos2(x, y);
                    raw.events.push(egui::Event::PointerMoved(pos));
                    raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Middle, pressed: true, modifiers: egui::Modifiers::NONE });
                    queued.push_back(vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Middle, pressed: false, modifiers: egui::Modifiers::NONE }]);
                }
            }
            Some((kind @ ("press" | "move" | "release"), xy)) => {
                if let Some((x, y)) = xy.split_once(':').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?))) {
                    let pos = egui::pos2(x, y);
                    raw.events.push(egui::Event::PointerMoved(pos));
                    match kind {
                        "press" => raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE }),
                        "release" => raw.events.push(release(pos)),
                        _ => {}
                    }
                }
            }
            // "wheel:x:y:dy[:shift+ctrl+cmd][:point]": the pointer to x,y and one wheel event (lines, or points with
            // `point` like a trackpad), with these modifier keys held
            Some(("wheel", spec)) => {
                let parts: Vec<&str> = spec.split(':').collect();
                if let [x, y, dy, rest @ ..] = &parts[..] {
                    if let (Ok(x), Ok(y), Ok(dy)) = (x.parse::<f32>(), y.parse::<f32>(), dy.parse::<f32>()) {
                        let m = rest.first().copied().unwrap_or("");
                        let (cmd, ctrl) = (m.contains("cmd"), m.contains("ctrl"));
                        let modifiers = egui::Modifiers { shift: m.contains("shift"), alt: m.contains("alt"), ctrl, mac_cmd: cmd && cfg!(target_os = "macos"), command: cmd || (ctrl && !cfg!(target_os = "macos")) };
                        let point = rest.contains(&"point");
                        let pos = egui::pos2(x, y);
                        raw.events.push(egui::Event::PointerMoved(pos));
                        raw.events.push(egui::Event::MouseWheel {
                            unit: if point { egui::MouseWheelUnit::Point } else { egui::MouseWheelUnit::Line },
                            delta: egui::vec2(0.0, dy),
                            phase: egui::TouchPhase::Move,
                            source: if point { egui::MouseWheelSource::Trackpad } else { egui::MouseWheelSource::Wheel },
                            modifiers,
                        });
                    }
                }
            }
            Some(("drag", xy)) => {
                let n: Vec<f32> = xy.split(':').filter_map(|v| v.parse().ok()).collect();
                if let [x1, y1, x2, y2] = n[..] {
                    let (a, b) = (egui::pos2(x1, y1), egui::pos2(x2, y2));
                    raw.events.push(egui::Event::PointerMoved(a));
                    raw.events.push(egui::Event::PointerButton { pos: a, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
                    const STEPS: usize = 10;
                    for k in 1..=STEPS {
                        queued.push_back(vec![egui::Event::PointerMoved(a.lerp(b, k as f32 / STEPS as f32))]);
                    }
                    queued.push_back(vec![release(b)]);
                }
            }
            _ => {}
        }
    }
    if !list.is_empty() || !queued.is_empty() {
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }
}

fn release(pos: egui::Pos2) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }
}

/// Test hook `GRAINEO_NATIVE_KEYS="cmd+q@8,cmd+shift+z@5"` (only with `GRAINEO_DATA_DIR`, macOS): posts a real
/// key event (down and up) into the app's own event queue the given seconds after the first frame. It runs through
/// AppKit like a typed key – menu key equivalents (⌘Q, ⌘Z …) first, then the window and egui – so it checks the menu
/// shortcuts without remote-controlling the computer: the events never leave this process. A helper thread posts
/// them (allowed from any thread), so they also arrive while the window is covered and egui paints nothing.
pub fn native_keys(ctx: &egui::Context) {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() || STARTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Ok(spec) = engine::env::var("GRAINEO_NATIVE_KEYS") else { return };
    let mut list: Vec<(String, f64)> = spec.split(',').filter_map(|t| t.rsplit_once('@').and_then(|(k, s)| Some((k.trim().to_lowercase(), s.trim().parse().ok()?)))).collect();
    list.sort_by(|a, b| a.1.total_cmp(&b.1));
    let ctx = ctx.clone();
    sysdirs::thread::spawn(move || {
        let start = sysdirs::clock::Instant::now();
        for (combo, at) in list {
            if let Some(wait) = std::time::Duration::from_secs_f64(at).checked_sub(start.elapsed()) {
                sysdirs::thread::sleep(wait);
            }
            engine::log(&format!("test native key: {combo} after {:.1} s", start.elapsed().as_secs_f64()));
            post_native_key(&combo);
            ctx.request_repaint();
        }
    });
}

/// With `GRAINEO_NATIVE_KEYS`: log which pressed keys reach egui (to see whether the menu took them first).
pub fn log_keys(raw: &egui::RawInput) {
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() || engine::env::var_os("GRAINEO_NATIVE_KEYS").is_none() {
        return;
    }
    for e in &raw.events {
        if let egui::Event::Key { key, pressed: true, modifiers, .. } = e {
            engine::log(&format!("test native key: egui gets {key:?} cmd={} shift={} alt={}", modifiers.command, modifiers.shift, modifiers.alt));
        }
    }
}

#[cfg(target_os = "macos")]
fn post_native_key(combo: &str) {
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2::msg_send;
    use objc2_core_foundation::CGPoint;
    use objc2_foundation::NSString;
    // "menu": list the key equivalents AppKit really has in the menu bar (diagnosis)
    if combo == "menu" {
        unsafe {
            let Some(app_class) = AnyClass::get(c"NSApplication") else { return };
            let app: *mut AnyObject = msg_send![app_class, sharedApplication];
            let main: *mut AnyObject = msg_send![app, mainMenu];
            if main.is_null() {
                engine::log("test menu: no main menu");
                return;
            }
            let n: isize = msg_send![main, numberOfItems];
            for i in 0..n {
                let top: *mut AnyObject = msg_send![main, itemAtIndex: i];
                let sub: *mut AnyObject = msg_send![top, submenu];
                if sub.is_null() {
                    continue;
                }
                let m: isize = msg_send![sub, numberOfItems];
                for j in 0..m {
                    let item: *mut AnyObject = msg_send![sub, itemAtIndex: j];
                    let title: *mut NSString = msg_send![item, title];
                    let key: *mut NSString = msg_send![item, keyEquivalent];
                    let mask: usize = msg_send![item, keyEquivalentModifierMask];
                    let enabled: Bool = msg_send![item, isEnabled];
                    let (title, key) = ((*title).to_string(), (*key).to_string());
                    if !key.is_empty() {
                        engine::log(&format!("test menu: {title:?} key={:?} mask={mask:#x} enabled={}", key, enabled.as_bool()));
                    }
                }
            }
        }
        return;
    }
    // "close" = the window's red close button, "terminate" = Quit from the Dock (both like the user does them)
    if combo == "close" || combo == "terminate" {
        unsafe {
            let Some(app_class) = AnyClass::get(c"NSApplication") else { return };
            let app: *mut AnyObject = msg_send![app_class, sharedApplication];
            if combo == "terminate" {
                let _: () = msg_send![app, performSelectorOnMainThread: objc2::sel!(terminate:), withObject: std::ptr::null_mut::<AnyObject>(), waitUntilDone: Bool::NO];
            } else {
                let windows: *mut AnyObject = msg_send![app, windows];
                let window: *mut AnyObject = if windows.is_null() { std::ptr::null_mut() } else { msg_send![windows, firstObject] };
                if !window.is_null() {
                    let _: () = msg_send![window, performSelectorOnMainThread: objc2::sel!(performClose:), withObject: std::ptr::null_mut::<AnyObject>(), waitUntilDone: Bool::NO];
                }
            }
        }
        return;
    }
    let mut flags: usize = 0;
    let mut key = "";
    for part in combo.split('+') {
        match part {
            "cmd" => flags |= 1 << 20,
            "shift" => flags |= 1 << 17,
            "ctrl" => flags |= 1 << 18,
            "alt" => flags |= 1 << 19,
            k => key = k,
        }
    }
    // ANSI virtual key codes (characters decide the menu match, the code the physical key)
    const CODES: &[(&str, u16)] = &[
        ("a", 0), ("s", 1), ("d", 2), ("f", 3), ("h", 4), ("g", 5), ("z", 6), ("x", 7), ("c", 8), ("v", 9), ("b", 11), ("q", 12),
        ("w", 13), ("e", 14), ("r", 15), ("y", 16), ("t", 17), ("1", 18), ("2", 19), ("3", 20), ("4", 21), ("6", 22), ("5", 23),
        ("=", 24), ("9", 25), ("7", 26), ("-", 27), ("8", 28), ("0", 29), ("]", 30), ("o", 31), ("u", 32), ("[", 33), ("i", 34),
        ("p", 35), ("l", 37), ("j", 38), ("'", 39), ("k", 40), ("\\", 42), (",", 43), ("/", 44), ("n", 45), ("m", 46), (".", 47),
        ("backspace", 51), ("escape", 53),
    ];
    let Some(&(_, code)) = CODES.iter().find(|(k, _)| *k == key) else {
        engine::log(&format!("test native key: unknown key {key}"));
        return;
    };
    let chars = match key {
        "backspace" => "\u{7f}".to_string(),
        "escape" => "\u{1b}".to_string(),
        k => k.to_string(),
    };
    let shown = if flags & (1 << 17) != 0 { chars.to_uppercase() } else { chars.clone() };
    unsafe {
        let (Some(app_class), Some(event_class)) = (AnyClass::get(c"NSApplication"), AnyClass::get(c"NSEvent")) else { return };
        let app: *mut AnyObject = msg_send![app_class, sharedApplication];
        let windows: *mut AnyObject = msg_send![app, windows];
        let window: *mut AnyObject = if windows.is_null() { std::ptr::null_mut() } else { msg_send![windows, firstObject] };
        let number: isize = if window.is_null() { 0 } else { msg_send![window, windowNumber] };
        // the window takes the key focus inside the app (as when the user works in it) without activating the
        // app: the event then goes through the key window first, like a typed key
        if !window.is_null() && engine::env::var_os("GRAINEO_NATIVE_KEYWINDOW").is_some() {
            let _: () = msg_send![window, makeKeyWindow];
            let key: *mut AnyObject = msg_send![app, keyWindow];
            engine::log(&format!("test native key: key window {}", if key.is_null() { "none" } else { "set" }));
        }
        let characters = NSString::from_str(&shown);
        // like a typed key: "ignoring modifiers" still contains the effect of ⇧ (⌘⇧Z → "Z")
        let plain = NSString::from_str(&shown);
        for kind in [10usize, 11usize] {
            // 10 = key down, 11 = key up
            let event: *mut AnyObject = msg_send![event_class, keyEventWithType: kind, location: CGPoint::new(0.0, 0.0), modifierFlags: flags, timestamp: 0.0f64, windowNumber: number, context: std::ptr::null_mut::<AnyObject>(), characters: &*characters, charactersIgnoringModifiers: &*plain, isARepeat: Bool::NO, keyCode: code];
            if !event.is_null() {
                let _: () = msg_send![app, postEvent: event, atStart: Bool::NO];
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn post_native_key(_combo: &str) {}

/// Test hook `GRAINEO_RECORD=<folder>@<fps>[:png]` (only with `GRAINEO_DATA_DIR`): writes the window image (like
/// `GRAINEO_SCREENSHOT`, physical pixels) every 1/fps s as `f_<milliseconds since the first frame>.jpg` (`:png` for PNG),
/// for the video tools in `tools/video`. The pointer is not part of the image. The window keeps redrawing while it
/// records; a frame that is still being encoded makes the next one wait, so the real rate can stay below `fps`.
fn record(ctx: &egui::Context) {
    struct Rec {
        start: sysdirs::clock::Instant,
        folder: std::path::PathBuf,
        interval: f64,
        next: f64,
        png: bool,
        tx: std::sync::mpsc::SyncSender<(String, egui::ColorImage)>,
    }
    static REC: Mutex<Option<Option<Rec>>> = Mutex::new(None);
    static WAITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
        return;
    }
    let Ok(spec) = engine::env::var("GRAINEO_RECORD") else { return };
    let mut g = REC.lock().unwrap();
    let rec = g.get_or_insert_with(|| {
        let (path, rest) = spec.rsplit_once('@')?;
        let (fps, png) = match rest.split_once(':') {
            Some((f, k)) => (f, k == "png"),
            None => (rest, false),
        };
        let fps: f64 = fps.trim().parse().ok().filter(|f: &f64| *f > 0.0)?;
        let folder = std::path::PathBuf::from(path.trim());
        sysdirs::vfs::create_dir_all(&folder).ok()?;
        let (tx, rx) = std::sync::mpsc::sync_channel::<(String, egui::ColorImage)>(6);
        let _ = sysdirs::thread::Builder::new().name("record-writer".into()).spawn(move || {
            for (p, img) in rx {
                let [w, h] = img.size;
                if p.ends_with(".png") {
                    let rgba: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                    if let Some(b) = image::RgbaImage::from_raw(w as u32, h as u32, rgba) {
                        let _ = b.save(&p);
                    }
                } else {
                    let rgb: Vec<u8> = img.pixels.iter().flat_map(|c| [c.r(), c.g(), c.b()]).collect();
                    if let Ok(f) = sysdirs::vfs::File::create(&p) {
                        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(f), 92);
                        let _ = enc.encode(&rgb, w as u32, h as u32, image::ExtendedColorType::Rgb8);
                    }
                }
            }
        });
        Some(Rec { start: sysdirs::clock::Instant::now(), folder, interval: 1.0 / fps, next: 0.0, png, tx })
    });
    let Some(rec) = rec else { return };
    let t = rec.start.elapsed().as_secs_f64();
    if t >= rec.next && !WAITING.swap(true, std::sync::atomic::Ordering::Relaxed) {
        rec.next = t + rec.interval;
        let name = format!("{}/f_{:07}.{}", rec.folder.display(), (t * 1000.0) as u64, if rec.png { "png" } else { "jpg" });
        let tx = rec.tx.clone();
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
            let _ = tx.try_send((name, (*img).clone()));
            WAITING.store(false, std::sync::atomic::Ordering::Relaxed);
        })));
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(10));
}

/// Test hook `GRAINEO_FILM_DUMP=<file.tsv>` (only with `GRAINEO_DATA_DIR`): writes the film list of the look tray once
/// (group, maker, short name, cassette code, body colour, band colour, ISO, mono) for `tools/video` (film wall).
fn dump_films() {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if engine::env::var_os("GRAINEO_DATA_DIR").is_none() || DONE.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Ok(path) = engine::env::var("GRAINEO_FILM_DUMP") else { return };
    if !develop::film::film_available() {
        return;
    }
    DONE.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut out = String::from("group\tmaker\tname\tcode\tbase\tband\tiso\tmono\n");
    let hex = |c: egui::Color32| format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b());
    let mut row = |group: &str, full: &str, mono: bool| {
        let n = &crate::film_names::display_names(&[full])[0];
        let st = crate::look_roll::style(full, mono);
        out.push_str(&format!("{group}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n", n.maker.unwrap_or(""), n.short, st.initials, hex(st.base), hex(st.band), st.iso.map(|i| i.to_string()).unwrap_or_default(), mono as u8));
    };
    for (cat, key, _) in crate::film_groups::GROUPS {
        let mut films: Vec<_> = develop::film::films().iter().filter(|f| f.category == cat).collect();
        films.sort_by_key(|f| f.name.to_lowercase());
        for f in films {
            row(key, &f.name, f.monochrome);
        }
    }
    for p in raw::film_profile::visible_profiles().iter() {
        row("looks", &p.name, false);
    }
    let _ = sysdirs::vfs::write(&path, out);
    engine::log(&format!("film dump: {path}"));
}
