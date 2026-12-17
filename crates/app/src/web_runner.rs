//! Browser runner (web version, phase 2): graineo's interface in a dedicated worker.
//!
//! eframe's web runner needs a DOM canvas on the page's main thread; here the interface worker owns an
//! `OffscreenCanvas` the page transferred, draws with egui-wgpu over WebGPU and receives input as messages
//! (`crates/web-app/demo/ui-worker.js` → [`event`]). The engine runs in a second WebAssembly module with threads
//! (`web-app` binary `engine-worker`); every job of [`engine::jobs::Worker`] goes there through
//! [`engine::wire::Wire`] ([`engine::link::install`]): frames out through the function the page registers
//! ([`start`]), frames back through [`engine_frame`].
//!
//! Only the browser build (`wasm32-unknown-unknown`) has this module.

use std::cell::RefCell;
use std::sync::Arc;

use eframe::egui_wgpu::{self, wgpu};
use wasm_bindgen::prelude::*;

use crate::App;

struct Runner {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    rs: egui_wgpu::RenderState,
    ctx: egui::Context,
    app: App,
    events: Vec<egui::Event>,
    /// canvas size in CSS pixels (= egui points) and the device pixel ratio
    size: egui::Vec2,
    dpr: f32,
    modifiers: egui::Modifiers,
    focused: bool,
    t0: f64,
}

thread_local! {
    static RUNNER: RefCell<Option<Runner>> = const { RefCell::new(None) };
    static WIRE: RefCell<Option<Arc<engine::wire::Wire>>> = const { RefCell::new(None) };
    /// requests to the page's main thread (e.g. `pick`: the folder picker), sent with the next frame
    static TO_PAGE: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Ask the page for something only its main thread can do (`pick`: the folder picker).
pub fn ask_page(op: &str) {
    TO_PAGE.with(|t| t.borrow_mut().push(op.to_string()));
}

/// Frames to the engine: the page's function `post(Uint8Array)` (it hands them to the engine worker).
struct PostTransport(js_sys::Function);

// SAFETY: the interface module has no threads (wasm32-unknown-unknown without atomics); the function is only ever
// touched on the one thread of the worker.
unsafe impl Send for PostTransport {}
unsafe impl Sync for PostTransport {}

impl engine::frame::Transport for PostTransport {
    fn send(&self, frame: engine::frame::Frame) {
        let bytes = js_sys::Uint8Array::from(frame.to_bytes().as_slice());
        let _ = self.0.call1(&JsValue::NULL, &bytes);
    }
}

/// A panic aborts the interface module (wasm without unwinding: the JS side only sees `RuntimeError: unreachable`).
/// The message, its place and the Rust functions on the stack go to the console and to `self.__graineoPanic`, which
/// the worker shows on the page's error page (`ui-worker.js`). After a panic the module must not be called again.
fn on_panic(info: &std::panic::PanicHookInfo) {
    // the JS stack names the Rust functions (wasm frames), the panic message alone only the line in `std`
    let stack = js_sys::Reflect::get(&js_sys::Error::new(""), &"stack".into()).ok().and_then(|v| v.as_string()).unwrap_or_default();
    web_sys::console::error_1(&format!("graineo panic: {info}\n{stack}").into());
    let calls = panic_calls(&stack);
    let text = if calls.is_empty() { info.to_string() } else { format!("{info}\nin {}", calls.join("\n ← ")) };
    let _ = js_sys::Reflect::set(&js_sys::global(), &"__graineoPanic".into(), &text.into());
}

/// The Rust functions of a JS stack of the interface module, innermost first, without the panic machinery, the
/// standard library and the hook itself; crate hashes (`[0123abcd]`) removed. At most eight.
fn panic_calls(stack: &str) -> Vec<String> {
    const SKIP: [&str; 8] = ["std::", "core::", "alloc::", "js_sys::", "<js_sys::", "__rustc::", "<std::", "<core::"];
    stack
        .lines()
        .filter_map(|l| {
            let f = l.split(".wasm.").nth(1)?.split(" (").next()?;
            let mut out = String::with_capacity(f.len());
            let mut rest = f;
            while let Some(i) = rest.find('[') {
                out.push_str(&rest[..i]);
                match rest[i..].find(']') {
                    Some(j) if rest[i + 1..i + j].chars().all(|c| c.is_ascii_hexdigit()) => rest = &rest[i + j + 1..],
                    _ => {
                        out.push('[');
                        rest = &rest[i + 1..];
                    }
                }
            }
            out.push_str(rest);
            Some(out)
        })
        // the hook itself and wasm-bindgen's export shims (`name_<hash>.command_export`) say nothing
        .filter(|f| !SKIP.iter().any(|s| f.starts_with(s)) && !f.contains("__wbg_") && !f.contains("web_runner::on_panic") && !f.ends_with(".command_export"))
        .take(8)
        .collect()
}

fn err(e: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&e.to_string())
}

/// Set up WebGPU on the transferred canvas, the link to the engine and the app. `width`/`height` in CSS pixels;
/// `post`: the page's function that carries a frame (`Uint8Array`) to the engine worker; `cells`: the buffer of the live
/// values both workers map ([`crate::web_cells`]); `stored`: what the page kept from earlier visits
/// (`{"settings": JSON text or null}`, [`crate::browser`]).
#[wasm_bindgen]
pub async fn start(canvas: web_sys::OffscreenCanvas, width: f32, height: f32, dpr: f32, post: js_sys::Function, cells: js_sys::SharedArrayBuffer, stored: String) -> Result<(), JsValue> {
    std::panic::set_hook(Box::new(on_panic));
    // builder starts not converted yet are named in the console; the interface goes on without that work
    sysdirs::thread::on_refusal(|m| web_sys::console::warn_1(&m.into()));
    engine::log::set_sink(|m| web_sys::console::log_1(&format!("ui: {m}").into()));
    // the settings live with the page (browser storage); installed before anything reads one
    let seed = serde_json::from_str::<serde_json::Value>(&stored).ok().and_then(|v| v.get("settings").and_then(|s| s.as_str()).map(str::to_string));
    library::settings::install(Box::new(library::settings::MemoryStore::new(seed.as_deref(), crate::browser::persist_settings)));
    // files of the data folder kept from earlier visits (export templates)
    let kept = serde_json::from_str::<serde_json::Value>(&stored).ok().and_then(|v| serde_json::from_value::<Vec<(String, String)>>(v.get("data")?.clone()).ok()).unwrap_or_default();
    crate::browser::kept_data_files(kept);
    crate::browser::announce_sidecars_in_folder();
    // the film data live with the computing core (fetched by the page when first used): the catalogue is asked for the
    // first time a film list is shown, not at start. The browser has no film for now (`film_available`): no catalogue
    if develop::film::film_available() {
        develop::film::on_missing_catalog(ask_film_catalog);
    }
    // before the first job: every Cancel/Generation/Latest from now on lives on the shared table
    crate::web_cells::install(cells);
    let wire = Arc::new(engine::wire::Wire::new(Arc::new(PostTransport(post))));
    engine::link::install(wire.clone());
    WIRE.with(|w| *w.borrow_mut() = Some(wire));
    let pw = (width * dpr).round().max(1.0) as u32;
    let ph = (height * dpr).round().max(1.0) as u32;
    canvas.set_width(pw);
    canvas.set_height(ph);
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::BROWSER_WEBGPU;
    let instance = wgpu::Instance::new(desc);
    let surface = instance.create_surface(wgpu::SurfaceTarget::OffscreenCanvas(canvas)).map_err(err)?;
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, compatible_surface: Some(&surface), force_fallback_adapter: false, apply_limit_buckets: false })
        .await
        .map_err(err)?;
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor {
            label: Some("graineo"),
            required_features: wgpu::Features::empty(),
            // photo textures up to the adapter's size
            required_limits: wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        })
        .await
        .map_err(err)?;
    let mut config = surface.get_default_config(&adapter, pw, ph).ok_or_else(|| err("surface not supported"))?;
    // egui's gamma-space path: a non-sRGB 8-bit format (as the desktop window without the float surface)
    if let Some(f) = surface.get_capabilities(&adapter).formats.iter().find(|f| matches!(f, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm)) {
        config.format = *f;
    }
    config.alpha_mode = wgpu::CompositeAlphaMode::Opaque;
    surface.configure(&device, &config);
    let renderer = egui_wgpu::Renderer::new(&device, config.format, egui_wgpu::RendererOptions::default());
    let rs = egui_wgpu::RenderState { adapter, instance, device, queue, target_format: config.format, renderer: Arc::new(egui::mutex::RwLock::new(renderer)) };
    crate::photo_display::init_state(rs.clone());
    let ctx = egui::Context::default();
    let app = App::new_in(&ctx);
    RUNNER.with(|r| {
        *r.borrow_mut() = Some(Runner { surface, config, rs, ctx, app, events: Vec::new(), size: egui::vec2(width, height), dpr, modifiers: egui::Modifiers::default(), focused: true, t0: js_sys::Date::now() })
    });
    Ok(())
}

/// The film catalogue from the computing core ([`engine::jobs::Job::FilmCatalog`]); the film lists draw again when it
/// arrives (until then they say that the film data are loading).
fn ask_film_catalog() {
    crate::browser::film_data_requested();
    let reply: engine::link::Reply = Box::new(|r| {
        if let engine::jobs::JobResult::FilmCatalog { films, papers } = r {
            crate::browser::film_data_arrived(films.len() + papers.len());
            develop::film::install_catalog(films, papers);
            RUNNER.with(|r| {
                if let Some(r) = r.borrow().as_ref() {
                    r.ctx.request_repaint();
                }
            });
        }
    });
    engine::link::current().submit(engine::jobs::Job::FilmCatalog, reply, Box::new(|| {}));
}

/// Test hook of the page (`?uipanic=<s>`): a panic in the interface – checks the error page.
#[wasm_bindgen]
pub fn test_panic() {
    panic!("test panic (?uipanic)");
}

/// A frame of the engine (bytes of [`engine::frame::Frame::to_bytes`]).
#[wasm_bindgen]
pub fn engine_frame(bytes: &[u8]) {
    let Some(frame) = engine::frame::Frame::from_bytes(bytes) else {
        engine::log("engine wire: cut-off frame from the engine");
        return;
    };
    let wire = WIRE.with(|w| w.borrow().clone());
    if let Some(w) = wire {
        w.receive(frame);
    }
}

/// The page started a new computing core because the old one stopped (a thread aborted; `ui-worker.js` dropped the
/// frames still queued for the old one): the wire forgets the old core, the app opens its photos again
/// ([`crate::core_restart`]).
#[wasm_bindgen]
pub fn engine_restarted() {
    let wire = WIRE.with(|w| w.borrow().clone());
    if let Some(w) = wire {
        let r = w.restart();
        engine::log(&format!("core restart: {} job(s) sent again, {} ended", r.again, r.ended));
    }
    crate::core_restart::stopped();
    repaint();
}

/// The new computing core runs (its main loop started).
#[wasm_bindgen]
pub fn engine_running() {
    crate::core_restart::running();
    repaint();
}

fn repaint() {
    RUNNER.with(|r| {
        if let Some(r) = r.borrow().as_ref() {
            r.ctx.request_repaint();
        }
    });
}

#[derive(serde::Deserialize)]
struct Mounted {
    /// the folder's path for the engine (`/web/<id>/<real name>`, served by the page's I/O worker; the interface shows its last part)
    root: String,
    /// its photos, relative to it (`a.jpg`, `Tag 1/b.raf`: subfolders too)
    files: Vec<String>,
    /// its XMP sidecars (relative path, text): in the folder or kept in the browser from an earlier visit (the newer
    /// of both)
    #[serde(default)]
    sidecars: Vec<(String, String)>,
    /// files the browser version cannot read, left out by the page (relative paths)
    #[serde(default)]
    skipped: Vec<String>,
}

/// The user chose a folder on the page (picker or file list); `json`: what the I/O worker mounted. The interface knows
/// its listing (`sysdirs::vfs::mount_listing`) and views it like a folder opened on the desktop.
#[wasm_bindgen]
pub fn folder_mounted(json: &str) {
    let Ok(m) = serde_json::from_str::<Mounted>(json) else { return };
    let dir = std::path::PathBuf::from(&m.root);
    // large folders: the first photos of each folder only (crate::web_folder_note)
    let (files, mut left) = crate::web_folder_note::cap_per_folder(m.files, crate::web_folder_note::MAX_PHOTOS_PER_FOLDER);
    left.unsupported = m.skipped.len();
    crate::web_folder_note::mounted(left);
    for (folder, entries) in crate::browser::folder_listings(&dir, files) {
        sysdirs::vfs::mount_listing(folder, entries);
    }
    for (name, text) in m.sidecars {
        sysdirs::vfs::memory::preload(dir.join(name), text.into_bytes());
    }
    // the answer to the app's folder dialog; a folder mounted without one (test runs, ?test=opfs) opens as a request
    if !crate::file_dialog::answer_folder(dir.clone()) {
        crate::open_request::push(crate::open_request::Opened::Folder(dir));
    }
    RUNNER.with(|r| {
        if let Some(r) = r.borrow().as_ref() {
            r.ctx.request_repaint();
        }
    });
}

/// The page's probe found a browser where the web version runs worse (no Relaxed SIMD or no folder access): the
/// interface says once that Chrome or Edge run it better (crate::web_folder_note).
#[wasm_bindgen]
pub fn browser_weaker() {
    crate::web_folder_note::browser_weaker();
    repaint();
}

/// The page's folder chooser ended without a folder (dialog cancelled, or its own button panel closed): the waiting
/// folder dialog ends like "Abbrechen", so the next click asks the page again.
#[wasm_bindgen]
pub fn folder_cancelled() {
    crate::file_dialog::cancel_folder();
}

/// A film file fetched on demand by the page (`{"state", "file", "size"}`, `crates/web-app/demo/io-worker.js`): the film
/// lists say that a film is loading or offer to try again ([`crate::browser::film_fetch`]).
#[wasm_bindgen]
pub fn film_fetch(json: &str) {
    crate::browser::film_fetch::report(json);
    RUNNER.with(|r| {
        if let Some(r) = r.borrow().as_ref() {
            r.ctx.request_repaint();
        }
    });
}

/// A report of the page's storage (`{"error": …}` or `{"writable": folder}`, `crates/web-app/demo/io-worker.js`).
#[wasm_bindgen]
pub fn store_event(json: &str) {
    crate::browser::report(json);
    RUNNER.with(|r| {
        if let Some(r) = r.borrow().as_ref() {
            r.ctx.request_repaint();
        }
    });
}

/// A file the interface asked for (`asset:<name>`, crate::web_assets), fetched by the worker; empty when it could not
/// be fetched. The Japanese font takes effect by loading the fonts again.
#[wasm_bindgen]
pub fn asset(name: &str, bytes: &[u8]) {
    crate::web_assets::delivered(name, bytes.to_vec());
    RUNNER.with(|r| {
        if let Some(r) = r.borrow().as_ref() {
            if name == crate::web_assets::JAPANESE_FONT {
                crate::lr::apply_theme(&r.ctx);
            }
            r.ctx.request_repaint();
        }
    });
}

#[derive(serde::Deserialize)]
struct Ev {
    t: String,
    #[serde(default)]
    x: f32,
    #[serde(default)]
    y: f32,
    #[serde(default)]
    b: u16,
    #[serde(default)]
    dx: f32,
    #[serde(default)]
    dy: f32,
    #[serde(default)]
    mode: u32,
    /// device of a wheel event decided by the page (wheel-kind.js): "wheel", "trackpad" or "" (unknown)
    #[serde(default)]
    src: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    down: bool,
    #[serde(default)]
    repeat: bool,
    #[serde(default)]
    alt: bool,
    #[serde(default)]
    ctrl: bool,
    #[serde(default)]
    shift: bool,
    #[serde(default)]
    meta: bool,
    #[serde(default)]
    w: f32,
    #[serde(default)]
    h: f32,
    #[serde(default)]
    dpr: f32,
}

fn button(b: u16) -> egui::PointerButton {
    match b {
        1 => egui::PointerButton::Middle,
        2 => egui::PointerButton::Secondary,
        3 => egui::PointerButton::Extra1,
        4 => egui::PointerButton::Extra2,
        _ => egui::PointerButton::Primary,
    }
}

/// One input event from the page (JSON, CSS pixels relative to the canvas).
#[wasm_bindgen]
pub fn event(json: &str) {
    let Ok(e) = serde_json::from_str::<Ev>(json) else { return };
    RUNNER.with(|r| {
        let mut r = r.borrow_mut();
        let Some(r) = r.as_mut() else { return };
        let m = egui::Modifiers { alt: e.alt, ctrl: e.ctrl, shift: e.shift, mac_cmd: e.meta, command: e.meta };
        if m != r.modifiers {
            r.events.push(egui::Event::ModifiersChanged(m));
        }
        r.modifiers = m;
        let pos = egui::pos2(e.x, e.y);
        match e.t.as_str() {
            "move" => r.events.push(egui::Event::PointerMoved(pos)),
            "down" | "up" => {
                r.events.push(egui::Event::PointerMoved(pos));
                r.events.push(egui::Event::PointerButton { pos, button: button(e.b), pressed: e.t == "down", modifiers: m });
            }
            "leave" => r.events.push(egui::Event::PointerGone),
            "wheel" => {
                // the wheel carries the pointer position; the pointer may not have moved since a pointer leave (resize, focus)
                r.events.push(egui::Event::PointerMoved(pos));
                if e.ctrl {
                    r.events.push(egui::Event::Zoom((-e.dy / 200.0).exp()));
                } else {
                    let (unit, delta, source) = crate::web_wheel::wheel_event(e.mode, &e.src, egui::vec2(-e.dx, -e.dy));
                    r.events.push(egui::Event::MouseWheel { unit, delta, modifiers: m, phase: egui::TouchPhase::Move, source });
                }
            }
            "key" => {
                if let Some(key) = egui::Key::from_name(&e.key) {
                    r.events.push(egui::Event::Key { key, physical_key: None, pressed: e.down, repeat: e.repeat, modifiers: m });
                }
                if e.down && e.key.chars().count() == 1 && !e.ctrl && !e.meta {
                    r.events.push(egui::Event::Text(e.key.clone()));
                }
            }
            "resize" => {
                r.size = egui::vec2(e.w, e.h);
                r.dpr = e.dpr.max(0.5);
                r.config.width = ((e.w * r.dpr).round() as u32).max(1);
                r.config.height = ((e.h * r.dpr).round() as u32).max(1);
                r.surface.configure(&r.rs.device, &r.config);
            }
            "focus" => r.focused = e.down,
            _ => {}
        }
    });
}

/// Run and paint one frame. Returns JSON `{"repaint": ms (-1 = only on input), "cursor": …, "page": [requests to the page]}`.
#[wasm_bindgen]
pub fn frame() -> String {
    RUNNER.with(|r| {
        let mut r = r.borrow_mut();
        let Some(r) = r.as_mut() else { return "{}".into() };
        let now = js_sys::Date::now();
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, r.size)),
            time: Some((now - r.t0) / 1000.0),
            events: std::mem::take(&mut r.events),
            focused: r.focused,
            max_texture_side: Some(r.rs.device.limits().max_texture_dimension_2d as usize),
            ..Default::default()
        };
        r.ctx.set_pixels_per_point(r.dpr);
        eframe::App::raw_input_hook(&mut r.app, &r.ctx, &mut input);
        let app = &mut r.app;
        let out = r.ctx.run_ui(input, |ui| app.frame_ui(ui, None));
        let ppp = r.dpr;
        let prims = r.ctx.tessellate(out.shapes, ppp);
        let screen = egui_wgpu::ScreenDescriptor { size_in_pixels: [r.config.width, r.config.height], pixels_per_point: ppp };
        let (device, queue) = (&r.rs.device, &r.rs.queue);
        let mut renderer = r.rs.renderer.write();
        for (id, deltas) in &out.textures_delta.set {
            for delta in deltas {
                renderer.update_texture(device, queue, *id, delta);
            }
        }
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("egui") });
        let extra = renderer.update_buffers(device, queue, &mut enc, &prims, &screen);
        let target = match r.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => Some(f),
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                r.surface.configure(device, &r.config);
                None
            }
            _ => None,
        };
        if let Some(target) = target {
            let view = target.texture.create_view(&wgpu::TextureViewDescriptor::default());
            {
                let pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("egui"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                let mut pass = pass.forget_lifetime();
                renderer.render(&mut pass, &prims, &screen);
            }
            queue.submit(extra.into_iter().chain(std::iter::once(enc.finish())));
            queue.present(target);
        }
        for id in &out.textures_delta.free {
            renderer.free_texture(id);
        }
        // short work queued for the interface (sysdirs::thread::background): after drawing, then draw once more
        if sysdirs::thread::run_queued() {
            r.ctx.request_repaint();
        }
        let delay = out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay.as_secs_f64() * 1000.0).unwrap_or(f64::INFINITY);
        let cursor = format!("{:?}", out.platform_output.cursor_icon);
        // files the interface wrote this frame (sidecars): to the page, which keeps them
        for (path, bytes) in sysdirs::vfs::memory::take_changes() {
            crate::browser::persist_file(&path, bytes.as_deref());
        }
        let mut page: Vec<serde_json::Value> = TO_PAGE.with(|t| std::mem::take(&mut *t.borrow_mut())).into_iter().map(serde_json::Value::String).collect();
        page.extend(crate::browser::take_requests());
        serde_json::json!({ "repaint": if delay.is_finite() { delay } else { -1.0 }, "cursor": cursor, "page": page }).to_string()
    })
}
