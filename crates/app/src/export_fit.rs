//! Does the chosen export format fit the photos? The raw formats and the scene-linear ones only exist for RAW photos,
//! the camera-profile DNG and the sensor layers only for Sigma X3F. A format that does not fit stays chosen: the
//! window says why the export cannot start and offers JPEG, the ways without the window say it in the status line.

use develop::export::Format;
use engine::image_kind::{self, ImageKind};

use crate::export_ui::Scope;
use crate::{lr, App};

/// Which photos a format needs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Misfit {
    /// only for RAW photos of any camera
    Raw,
    /// only for Sigma X3F
    X3f,
}

impl Misfit {
    fn text(self, format: Format) -> String {
        let name = crate::export_summary::format_name(format);
        match self {
            Misfit::Raw => crate::trf!("{a} gibt es nur für RAW-Fotos", a = name),
            Misfit::X3f => crate::trf!("{a} gibt es nur für Sigma-X3F", a = name),
        }
    }
}

/// Why `format` does not fit photos of which all are developable RAWs (`raw_ok`) or all are X3F (`x3f_only`).
pub(crate) fn misfit(format: Format, raw_ok: bool, x3f_only: bool) -> Option<Misfit> {
    if format.is_finished_image() || x3f_only {
        return None;
    }
    let raw = format.is_scene_linear() || format == Format::Dng;
    match raw {
        true => (!raw_ok).then_some(Misfit::Raw),
        false => Some(Misfit::X3f),
    }
}

impl App {
    /// The notice over the list of the export window; its remedy chooses JPEG.
    pub(crate) fn export_misfit_notice(&mut self, ui: &mut eframe::egui::Ui, scope: &Scope) {
        let Some(m) = scope.misfit else { return };
        if lr::notice_line(ui, lr::NoticeKind::Warn, &m.text(self.export_format), Some("Als JPEG exportieren")) {
            self.export_format = Format::Jpeg { quality: 92 };
        }
    }

    /// An export of `items` with a format that does not fit them is refused (the reason in the status line). Also for
    /// the ways without the window (template from the menu, export again).
    pub(crate) fn export_refuse_misfit(&mut self, items: &[usize]) -> bool {
        if self.export_original || self.export_format.is_finished_image() {
            return false;
        }
        let kinds: Vec<ImageKind> = items.iter().filter_map(|&i| self.entries.get(i)).map(|e| image_kind::of(&e.path)).collect();
        let x3f_only = kinds.iter().all(|k| *k == ImageKind::Foveon);
        let raw_ok = kinds.iter().all(|k| matches!(k, ImageKind::Foveon | ImageKind::Raw));
        let Some(m) = misfit(self.export_format, raw_ok, x3f_only) else { return false };
        self.status = m.text(self.export_format);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;

    #[test]
    fn formats_and_their_photos() {
        let exr = Format::Exr { half: true };
        for f in [Format::Jpeg { quality: 80 }, Format::Tiff16, Format::Png16, Format::WEBP_DEFAULT, Format::JXL_DEFAULT] {
            assert_eq!(misfit(f, false, false), None, "{f:?}");
        }
        for f in [Format::Dng, Format::TiffFloat, exr] {
            assert_eq!((misfit(f, false, false), misfit(f, true, false), misfit(f, true, true)), (Some(Misfit::Raw), None, None), "{f:?}");
        }
        for f in [Format::DngProfiles, Format::RawLayers] {
            assert_eq!((misfit(f, false, false), misfit(f, true, false), misfit(f, true, true)), (Some(Misfit::X3f), Some(Misfit::X3f), None), "{f:?}");
        }
    }

    /// The chosen format survives photos it does not fit and an empty scope; the export is refused instead of writing
    /// something else.
    #[test]
    fn chosen_format_never_turns_into_another() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let dir = sysdirs::temp_dir().join(format!("graineo-export-fit-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        image::RgbImage::from_pixel(64, 48, image::Rgb([90, 110, 120])).save(dir.join("photo.png")).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let _app_lock = crate::ui_test::app_lock();
        let mut a = App::new(&cc);
        a.open_folder_inner(dir.clone());
        a.export_scope = 2;
        a.export_original = false;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 1400.0));
        for f in [Format::Dng, Format::DngProfiles, Format::TiffFloat, Format::RawLayers, Format::Exr { half: false }] {
            a.export_format = f;
            for unreachable in [false, true] {
                a.entries[0].state = if unreachable { 2 } else { 0 };
                for _ in 0..2 {
                    let _ = crate::ui_test::run(&ctx, egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                        a.export_controls(ui);
                    });
                }
                assert_eq!(a.export_format, f, "unreachable {unreachable}");
            }
            a.status.clear();
            assert!(!a.export_requested(&ctx, vec![0]), "{f:?} started");
            assert!(a.status.contains(&crate::export_summary::format_name(f)), "{}", a.status);
        }
        drop(a);
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }
}
