//! System notices for work that ends while graineo is not in front (an import of hours): one line without a path,
//! e.g. "Import fertig · 59 980 Fotos". Only when graineo is not the front window, and only with the switch in
//! the import template permits it (`importNotify` is the default, on by default).
//!
//! - macOS: `UNUserNotificationCenter` – only inside the app bundle (the API needs a bundle identifier); permission is
//!   asked once, the first time the user lets an import go on in the background (E4, [`ask_if`]). Without a bundle
//!   or without permission the Dock icon bounces once instead.
//! - Windows: the taskbar button flashes (a toast needs an installed app identity, the zip has none).
//! - Linux: `notify-send` if present, else the window asks for attention.
//!
//! Test runs (`GRAINEO_DATA_DIR`) never ask the system: `GRAINEO_NOTIFY_TEST=1` writes `notify: <text>` (and
//! `notify: permission`) to stderr instead, also when graineo is in front.

use eframe::egui;

/// Default for new import templates.
pub fn enabled() -> bool {
    library::settings::value("importNotify").as_bool().unwrap_or(true)
}

fn test_run() -> bool {
    engine::env::var_os("GRAINEO_DATA_DIR").is_some()
}

fn test_trace() -> bool {
    test_run() && engine::env::var_os("GRAINEO_NOTIFY_TEST").is_some()
}

/// Ask for permission to send notices, once (the first time an import goes on in the background).
pub fn ask_if(ctx: &egui::Context, notify: bool) {
    let _ = ctx;
    if !notify || library::settings::value("importNotifyAsked").as_bool() == Some(true) {
        return;
    }
    library::settings::set("importNotifyAsked", serde_json::json!(true));
    if test_run() {
        if test_trace() {
            eprintln!("notify: permission");
        }
        return;
    }
    #[cfg(target_os = "macos")]
    mac::request_permission();
}

/// Show a notice if graineo is not in front.
pub fn show(ctx: &egui::Context, text: &str) {
    show_if(ctx, text, enabled());
}

pub fn show_if(ctx: &egui::Context, text: &str, notify: bool) {
    if !notify {
        return;
    }
    if test_run() {
        if test_trace() {
            eprintln!("notify: {text}");
        }
        return;
    }
    if ctx.input(|i| i.viewport().focused.unwrap_or(true)) {
        return;
    }
    engine::log(&format!("notice: {text}"));
    #[cfg(target_os = "macos")]
    if mac::post(text) {
        return;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if sysdirs::process::Command::new("notify-send").args(["graineo", text]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().is_ok() {
        return;
    }
    // Dock icon bounces once / taskbar button flashes
    ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
}

#[cfg(target_os = "macos")]
mod mac {
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;

    #[link(name = "UserNotifications", kind = "framework")]
    extern "C" {}

    /// UNAuthorizationOptionAlert | UNAuthorizationOptionSound
    const OPTIONS: usize = (1 << 2) | (1 << 1);

    /// Inside an app bundle (the notification center throws without a bundle identifier).
    fn in_bundle() -> bool {
        let app = std::env::current_exe().is_ok_and(|p| p.to_string_lossy().contains(".app/Contents/MacOS/"));
        app && unsafe {
            let bundle: Option<Retained<AnyObject>> = msg_send![class!(NSBundle), mainBundle];
            let Some(b) = bundle else { return false };
            let id: Option<Retained<NSString>> = msg_send![&*b, bundleIdentifier];
            id.is_some()
        }
    }

    fn center() -> Option<Retained<AnyObject>> {
        if !in_bundle() {
            return None;
        }
        unsafe { msg_send![class!(UNUserNotificationCenter), currentNotificationCenter] }
    }

    pub fn request_permission() {
        let Some(c) = center() else { return };
        let block = RcBlock::new(|granted: Bool, _error: *mut AnyObject| {
            engine::log(&format!("notice: permission {}", if granted.as_bool() { "granted" } else { "denied" }));
        });
        unsafe {
            let _: () = msg_send![&*c, requestAuthorizationWithOptions: OPTIONS, completionHandler: &*block];
        }
    }

    /// Post a notice; `false` without a bundle (the caller lets the Dock icon bounce).
    pub fn post(text: &str) -> bool {
        let Some(c) = center() else { return false };
        unsafe {
            let content: Retained<AnyObject> = msg_send![class!(UNMutableNotificationContent), new];
            let _: () = msg_send![&*content, setTitle: &*NSString::from_str("graineo")];
            let _: () = msg_send![&*content, setBody: &*NSString::from_str(text)];
            let id = NSString::from_str(&format!("graineo-{}", library::now()));
            let request: Retained<AnyObject> = msg_send![class!(UNNotificationRequest), requestWithIdentifier: &*id, content: &*content, trigger: std::ptr::null::<AnyObject>()];
            let _: () = msg_send![&*c, addNotificationRequest: &*request, withCompletionHandler: std::ptr::null::<AnyObject>()];
        }
        true
    }
}
