//! Linux without libgphoto2: the command that installs it in this distribution, to copy (graineo never runs it).
//!
//! The distribution is told from `/etc/os-release`. Only distributions whose package is known get a command; for all
//! others, and where the system is not changed by the package manager (image-based variants, SteamOS), the line only
//! names the library. Package names as of 30.12.2026 from packages.debian.org, packages.ubuntu.com,
//! packages.fedoraproject.org, archlinux.org and the openSUSE build service.

use std::sync::OnceLock;

use eframe::egui;

use crate::lr;

/// Releases of Debian and Ubuntu whose package still has the name from before the change to 64-bit times.
const OLD: [&str; 9] = ["buster", "bullseye", "bookworm", "bionic", "focal", "jammy", "mantic", "chimaera", "daedalus"];
/// The later ones (`libgphoto2-6t64`).
const NEW: [&str; 10] = ["trixie", "forky", "sid", "excalibur", "kali-rolling", "noble", "oracular", "plucky", "questing", "resolute"];

/// The install command for the system this `os-release` describes; `None`: not known.
fn command(os_release: &str) -> Option<String> {
    let get = |key: &str| {
        let line = os_release.lines().find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('='))?;
        Some(line.trim_matches(['"', '\'']).to_lowercase()).filter(|v| !v.is_empty())
    };
    let id = get("ID")?;
    // systems whose root is an image: the package manager does not change them
    let image = ["silverblue", "kinoite", "sericea", "sway-atomic", "onyx", "budgie-atomic", "cosmic-atomic", "coreos", "iot"];
    if get("VARIANT_ID").is_some_and(|v| image.contains(&v.as_str())) || ["steamos", "opensuse-microos", "opensuse-aeon", "opensuse-kalpa"].contains(&id.as_str()) {
        return None;
    }
    let like = get("ID_LIKE").unwrap_or_default();
    let is = |name: &str| id == name || like.split_whitespace().any(|l| l == name);
    if is("debian") || is("ubuntu") {
        // a relative names the release it builds on
        let code = ["UBUNTU_CODENAME", "DEBIAN_CODENAME", "VERSION_CODENAME"].iter().filter_map(|k| get(k)).find(|c| OLD.contains(&c.as_str()) || NEW.contains(&c.as_str()));
        let version = get("VERSION_ID").and_then(|v| v.parse::<f32>().ok());
        let new = match (code, id.as_str(), version) {
            (Some(c), ..) => NEW.contains(&c.as_str()),
            (None, "ubuntu", Some(v)) => v >= 24.04,
            (None, "debian" | "raspbian", Some(v)) => v >= 13.0,
            // Debian testing and unstable have no version
            (None, "debian", None) => true,
            _ => return None,
        };
        return Some(format!("sudo apt install {}", if new { "libgphoto2-6t64" } else { "libgphoto2-6" }));
    }
    if is("fedora") || is("rhel") {
        return Some("sudo dnf install libgphoto2".into());
    }
    if is("arch") {
        return Some("sudo pacman -S libgphoto2".into());
    }
    if is("suse") || is("opensuse") {
        return Some("sudo zypper install libgphoto2-6".into());
    }
    None
}

/// The command for this computer, read once. Test aid (with `GRAINEO_DATA_DIR`): `GRAINEO_OS_RELEASE=<file>`.
fn here() -> Option<&'static str> {
    static HERE: OnceLock<Option<String>> = OnceLock::new();
    HERE.get_or_init(|| {
        let test = engine::env::var_os("GRAINEO_DATA_DIR").and_then(|_| engine::env::var_os("GRAINEO_OS_RELEASE"));
        if let Some(f) = test {
            return command(&sysdirs::vfs::read_to_string(f).ok()?);
        }
        if !cfg!(target_os = "linux") || std::path::Path::new("/run/ostree-booted").exists() {
            return None;
        }
        let text = ["/etc/os-release", "/usr/lib/os-release"].iter().find_map(|f| std::fs::read_to_string(f).ok())?;
        command(&text)
    })
    .as_deref()
}

/// Which library is missing and below it the command with its copy button; without a known command only the line, how
/// to get the library as tooltip. Returns: copy button clicked.
pub(super) fn show(ui: &mut egui::Ui, name: &str) -> bool {
    lines(ui, name, here())
}

fn lines(ui: &mut egui::Ui, name: &str, command: Option<&str>) -> bool {
    let title = egui::RichText::new(crate::trf!("Kamera per USB: {a} fehlt", a = name)).small().color(lr::TEXT_DIM());
    let r = ui.add(egui::Label::new(title).truncate().sense(egui::Sense::hover()));
    let Some(command) = command else {
        lr::hover_tip(ui, &r, &crate::trf!("Zum Lesen von Kameras braucht graineo die Bibliothek {a}. Über die Paketverwaltung installieren; ein Neustart ist nicht nötig.", a = name));
        return false;
    };
    let font = egui::FontId::monospace(11.0);
    let text = ui.painter().layout_no_wrap(command.to_string(), font.clone(), lr::TEXT());
    let button = egui::vec2(24.0, 22.0);
    // its own width, so the line also stands centred in the empty grid
    let size = egui::vec2(text.size().x + 6.0 + button.x, button.y);
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add(egui::Label::new(egui::RichText::new(command).font(font).color(lr::TEXT())));
        let copied = egui::Id::unique("libgphoto2-command-copied");
        let now = ui.input(|i| i.time);
        let done = ui.data(|d| d.get_temp::<f64>(copied)).is_some_and(|t| now - t < 2.0);
        let (icon, tip) = if done { (lr::Icon::Check, "Kopiert") } else { (lr::Icon::Copy, "Befehl kopieren") };
        let clicked = lr::icon_button_sized(ui, icon, false, crate::tr(tip), button, 14.0);
        if clicked {
            ui.ctx().copy_text(command.to_string());
            ui.data_mut(|d| d.insert_temp(copied, now));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(2050));
        }
        clicked
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_button_copies_the_command() {
        let ctx = egui::Context::default();
        lr::apply_theme(&ctx);
        let mut frame = |events| {
            let mut end = egui::Rect::NOTHING;
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 200.0))), events, ..Default::default() };
            let out = crate::ui_test::run(&ctx, input, |ui| {
                lines(ui, "libgphoto2", Some("sudo dnf install libgphoto2"));
                end = ui.min_rect();
            });
            let copied: Vec<String> = out.platform_output.commands.iter().filter_map(|c| if let egui::OutputCommand::CopyText(t) = c { Some(t.clone()) } else { None }).collect();
            (end, copied)
        };
        let (_, nothing) = frame(vec![]);
        assert!(nothing.is_empty());
        let (rect, _) = frame(vec![]);
        // the button ends the second line
        let width = ctx.fonts_mut(|f| f.layout_no_wrap("sudo dnf install libgphoto2".into(), egui::FontId::monospace(11.0), lr::TEXT()).size().x);
        let pos = egui::pos2(rect.left() + width + 18.0, rect.bottom() - 11.0);
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut copied = frame(vec![egui::Event::PointerMoved(pos), button(true)]).1;
        copied.extend(frame(vec![button(false)]).1);
        assert_eq!(copied, ["sudo dnf install libgphoto2"]);
    }

    #[test]
    fn the_command_of_each_distribution() {
        const OLD: Option<&str> = Some("sudo apt install libgphoto2-6");
        const T64: Option<&str> = Some("sudo apt install libgphoto2-6t64");
        const DNF: Option<&str> = Some("sudo dnf install libgphoto2");
        const PACMAN: Option<&str> = Some("sudo pacman -S libgphoto2");
        const ZYPPER: Option<&str> = Some("sudo zypper install libgphoto2-6");
        for (text, expected) in [
            ("PRETTY_NAME=\"Ubuntu 22.04.5 LTS\"\nNAME=\"Ubuntu\"\nVERSION_ID=\"22.04\"\nVERSION_CODENAME=jammy\nID=ubuntu\nID_LIKE=debian\nUBUNTU_CODENAME=jammy\n", OLD),
            ("NAME=\"Ubuntu\"\nVERSION_ID=\"24.04\"\nVERSION_CODENAME=noble\nID=ubuntu\nID_LIKE=debian\nUBUNTU_CODENAME=noble\n", T64),
            // a release later than this list
            ("ID=ubuntu\nID_LIKE=debian\nVERSION_ID=\"27.04\"\nVERSION_CODENAME=zesty2\n", T64),
            ("PRETTY_NAME=\"Debian GNU/Linux 12 (bookworm)\"\nVERSION_ID=\"12\"\nVERSION_CODENAME=bookworm\nID=debian\n", OLD),
            ("VERSION_ID=\"13\"\nVERSION_CODENAME=trixie\nID=debian\n", T64),
            ("PRETTY_NAME=\"Debian GNU/Linux forky/sid\"\nVERSION_CODENAME=forky\nID=debian\n", T64),
            ("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\nVERSION_ID=\"21.3\"\nVERSION_CODENAME=virginia\nUBUNTU_CODENAME=jammy\n", OLD),
            ("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\nVERSION_ID=\"22\"\nVERSION_CODENAME=wilma\nUBUNTU_CODENAME=noble\n", T64),
            ("ID=linuxmint\nID_LIKE=debian\nVERSION_ID=\"6\"\nVERSION_CODENAME=faye\nDEBIAN_CODENAME=bookworm\n", OLD),
            // a relative of an unknown base: no guess
            ("ID=newdeb\nID_LIKE=debian\nVERSION_ID=\"3\"\n", None),
            ("NAME=\"Fedora Linux\"\nID=fedora\nVERSION_ID=43\nVARIANT_ID=workstation\n", DNF),
            ("ID=fedora\nVERSION_ID=43\nVARIANT_ID=silverblue\n", None),
            ("ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\nVERSION_ID=\"9.5\"\n", DNF),
            ("NAME=\"Arch Linux\"\nID=arch\nBUILD_ID=rolling\n", PACMAN),
            ("ID=manjaro\nID_LIKE=arch\n", PACMAN),
            ("ID=steamos\nID_LIKE=arch\n", None),
            ("ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\nVERSION_ID=\"20261228\"\n", ZYPPER),
            ("ID=\"opensuse-leap\"\nID_LIKE=\"suse opensuse\"\nVERSION_ID=\"16.0\"\n", ZYPPER),
            ("ID=nixos\n", None),
            ("ID=org.freedesktop.platform\nVERSION_ID=25.08\n", None),
            ("", None),
        ] {
            assert_eq!(command(text).as_deref(), expected, "{text}");
        }
    }
}
