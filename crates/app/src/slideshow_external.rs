//! The slideshow on a second screen (`slideshow.rs` draws it, this file gives it a window of its own).
//!
//! The show is the same one: [`App::slideshow_ui`] runs inside an immediate viewport, a borderless window that
//! covers the chosen screen (and goes full screen there: its own Space, no menu bar, no Dock), while the main window
//! stays the normal app. Keys pressed in the show's window act on the show (Esc ends it, rating keys rate the photo
//! shown); in the main window a small control (previous, pause, next, end) sits at the bottom right. The show ends
//! when its window is closed or the screen is gone (unplugged, AirPlay dropped). The options of the show have a row
//! "Bildschirm" that moves the running show to another screen (same photo, same state).
//!
//! An immediate viewport is drawn only together with its parent, so while the show moves (dissolve, Ken Burns) the
//! tick asks for frames of both windows.
//!
//! Test hooks: `GRAINEO_FAKE_SCREEN="x,y,w,h"` and `GRAINEO_FAKE_SCREEN_GONE=<s>` (`external_screen.rs`),
//! `GRAINEO_SLIDESHOW_SCREEN=Test` to start the show on that screen with `GRAINEO_SLIDESHOW=<s>`,
//! `GRAINEO_SLIDESHOW_FRAMES=1` (stderr `slideshow-frames main=<n> show=<n> window=<x,y,w,h>` once a second: frames of
//! each window, place of the show's window in units of the desktop),
//! `GRAINEO_SLIDESHOW_TEST` with `screen=<Name|this>@<s>` and `remote=prev|pause|next|end@<s>`.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;

use eframe::egui;
use egui::Vec2;

use crate::external_screen::{self, Screen};
use crate::{lr, App};

/// Screen asked for by the library menu (its id); started by the app in the next frame.
static REQUESTED: Mutex<Option<u32>> = Mutex::new(None);

pub fn request_on(screen: u32) {
    if let Ok(mut r) = REQUESTED.lock() {
        *r = Some(screen);
    }
}

pub fn take_request() -> Option<u32> {
    REQUESTED.lock().ok().and_then(|mut r| r.take())
}

/// Title of the menu entry for a screen.
pub fn menu_title(name: &str) -> String {
    crate::trf!("Diashow auf {name}", name = name)
}

fn viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("slideshow-external")
}

/// Frames drawn since the last report (test hook `GRAINEO_SLIDESHOW_FRAMES`).
static MAIN_FRAMES: AtomicU32 = AtomicU32::new(0);
static SHOW_FRAMES: AtomicU32 = AtomicU32::new(0);
/// Place of the show's window (units of the desktop).
static SHOW_PLACE: Mutex<Option<egui::Rect>> = Mutex::new(None);
/// Second of the last report (f64 bits).
static REPORTED_AT: AtomicU64 = AtomicU64::new(0);

fn frames_hook() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| engine::env::var("GRAINEO_SLIDESHOW_FRAMES").is_ok_and(|v| v == "1"))
}

fn report_frames(now: f64) {
    let last = f64::from_bits(REPORTED_AT.load(Ordering::Relaxed));
    if now - last >= 1.0 {
        REPORTED_AT.store(now.to_bits(), Ordering::Relaxed);
        let (m, s) = (MAIN_FRAMES.swap(0, Ordering::Relaxed), SHOW_FRAMES.swap(0, Ordering::Relaxed));
        if last > 0.0 {
            let place = SHOW_PLACE.lock().ok().and_then(|p| *p).map_or(String::new(), |r| format!(" window={:.0},{:.0},{:.0},{:.0}", r.min.x, r.min.y, r.width(), r.height()));
            eprintln!("slideshow-frames main={m} show={s}{place}");
        }
    }
}

impl App {
    /// Start the show on `screen` (the main window stays as it is).
    pub(crate) fn open_slideshow_external(&mut self, ctx: &egui::Context, screen: Screen) {
        if self.slideshow.open {
            self.close_slideshow(ctx);
        }
        self.open_slideshow_on(ctx, Some(screen));
    }

    /// Every pass while the show runs on another screen: its window, the control in the main window and the check
    /// that the screen is still there. One call in the main pass, before anything returns early.
    pub(crate) fn slideshow_external_tick(&mut self, ctx: &egui::Context) {
        let hook = frames_hook();
        if hook {
            MAIN_FRAMES.fetch_add(1, Ordering::Relaxed);
        }
        let Some(screen) = self.slideshow.external.clone() else { return };
        if !self.slideshow.open {
            return;
        }
        // the screen is gone: the show ends, nothing else (the main window was never touched)
        match external_screen::still_there(ctx, screen.id) {
            Some(now) if now != screen => self.slideshow.external = Some(now),
            Some(_) => {}
            None => {
                engine::log("slideshow: the screen is gone, the show ends");
                self.status = crate::tr("Bildschirm getrennt – Diashow beendet").to_string();
                self.close_slideshow(ctx);
                ctx.request_repaint();
                return;
            }
        }
        // the show window is drawn with this pass: frames for both while the picture moves, else a slow beat
        if self.slideshow.wants_frames() {
            ctx.request_repaint();
            ctx.request_repaint_of(viewport_id());
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        let screen = self.slideshow.external.clone().unwrap_or(screen);
        ctx.show_viewport_immediate(viewport_id(), external_screen::cover(&screen), |ui, _class| {
            let ctx = ui.ctx().clone();
            if hook {
                SHOW_FRAMES.fetch_add(1, Ordering::Relaxed);
                if let Ok(mut p) = SHOW_PLACE.lock() {
                    *p = ctx.input(|i| i.viewport().outer_rect).map(|r| r * external_screen::unit(&ctx));
                }
            }
            if ctx.input(|i| i.viewport().close_requested()) {
                self.close_slideshow(&ctx);
                return;
            }
            self.slideshow_ui(ui);
        });
        // full screen once the window is there (a real display only: the test screen is a rectangle on the
        // machine's own screen and must not take it over)
        if self.slideshow.open && screen.is_real() && !self.slideshow.external_fs_sent {
            self.slideshow.external_fs_sent = true;
            self.slideshow.expect_fs = true;
            ctx.send_viewport_cmd_to(viewport_id(), egui::ViewportCommand::Fullscreen(true));
        }
        if self.slideshow.open {
            self.slideshow_remote(ctx);
            if hook {
                report_frames(ctx.input(|i| i.time));
            }
        }
    }

    /// The control in the main window: previous, pause/play, next, end.
    fn slideshow_remote(&mut self, ctx: &egui::Context) {
        let paused = self.slideshow.paused;
        let icons = [(lr::Icon::CaretLeft, "Voriges Foto", "slideshow_prev"), (if paused { lr::Icon::Play } else { lr::Icon::Pause }, if paused { "Weiter abspielen" } else { "Anhalten" }, "slideshow_pause"), (lr::Icon::Chevron, "Nächstes Foto", "slideshow_next"), (lr::Icon::X, "Diashow beenden", "slideshow_end")];
        let mut cmd = None;
        egui::Area::new(egui::Id::new("slideshow-remote")).order(egui::Order::Foreground).anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -16.0)).show(ctx, |ui| {
            egui::Frame::new().fill(lr::PANEL()).stroke(egui::Stroke::new(1.0, lr::gray(0x3a))).corner_radius(4.0).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for (n, (icon, tip, key)) in icons.into_iter().enumerate() {
                        if ui.allocate_ui(Vec2::new(26.0, 24.0), |ui| lr::icon_button_hint(ui, icon, false, &lr::with_shortcut(tip, key))).inner {
                            cmd = Some(n);
                        }
                    }
                });
            });
        });
        if let Some(n) = cmd {
            self.slideshow_remote_command(ctx, n);
        }
    }

    /// What a button of the control does (0 previous, 1 pause/play, 2 next, 3 end); the test hook presses the same.
    pub(crate) fn slideshow_remote_command(&mut self, ctx: &egui::Context, n: usize) {
        let now = ctx.input(|i| i.time);
        match n {
            0 => self.slideshow_go(-1),
            1 => self.slideshow_pause(now),
            2 => self.slideshow_go(1),
            _ => self.close_slideshow(ctx),
        }
        ctx.request_repaint();
    }
}
