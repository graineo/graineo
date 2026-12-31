//! The rows of the export settings, grouped as the export window shows them (`export_window`): format, size,
//! metadata, Foveon, target, afterwards. Each group draws its rows over the available width; the window shows one
//! group at a time below its summary row. Rows that do not apply to the chosen format are left out while
//! [`hide_unavailable`] is on (the window), otherwise greyed out.

use std::cell::Cell;

use eframe::egui;

use crate::lr;

use crate::App;
use engine::image_kind;
use develop::export::{Engine, Format, OutputSize};
use graineo_color::Space;

/// Width of the row labels.
pub(crate) const LABEL_W: f32 = 88.0;
/// Height of one row.
pub(crate) const ROW_H: f32 = 28.0;

/// What the photos of an export allow (formats, HDR, Foveon) and which photos it takes.
#[derive(Default, Clone)]
pub(crate) struct Scope {
    /// the photos "Export" takes
    pub items: Vec<usize>,
    /// left out: original not reachable
    pub unreachable: usize,
    pub has_x3f: bool,
    /// only Sigma X3F (camera DNG, sensor layers)
    pub x3f_only: bool,
    /// only developable RAWs (scene-linear formats)
    pub raw_ok: bool,
    /// one of the photos gets an HDR gain map
    pub has_hdr: bool,
    /// a finished image is written (JPEG, JPEG XL, TIFF 16, PNG; not the originals)
    pub finished: bool,
    /// the chosen format does not exist for these photos (`export_fit.rs`)
    pub misfit: Option<crate::export_fit::Misfit>,
}

thread_local! {
    static HIDE: Cell<bool> = const { Cell::new(false) };
}

/// While `on`: rows that do not apply are not drawn at all (instead of greyed out). The window draws its groups with
/// it on (rows that do not apply disappear).
pub(crate) fn hide_unavailable<R>(on: bool, add: impl FnOnce() -> R) -> R {
    let before = HIDE.with(|h| h.replace(on));
    let r = add();
    HIDE.with(|h| h.set(before));
    r
}

/// Row: label on the left (fixed width), controls on the right, fixed height; clipped to the column.
pub(crate) fn row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    row_if(ui, label, true, add);
}

/// [`row`], greyed out when `enabled` is false (the row keeps its place), left out under [`hide_unavailable`].
pub(crate) fn row_if(ui: &mut egui::Ui, label: &str, enabled: bool, add: impl FnOnce(&mut egui::Ui)) {
    row_with(ui, Some(label), enabled, add);
}

/// A row over the whole width, without a label column (the first row of a group, whose title says what it is).
pub(crate) fn row_wide(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    row_with(ui, None, true, add);
}

/// [`row_wide`], greyed out or left out like [`row_if`].
pub(crate) fn row_wide_if(ui: &mut egui::Ui, enabled: bool, add: impl FnOnce(&mut egui::Ui)) {
    row_with(ui, None, enabled, add);
}

fn row_with(ui: &mut egui::Ui, label: Option<&str>, enabled: bool, add: impl FnOnce(&mut egui::Ui)) {
    if !enabled && HIDE.with(|h| h.get()) {
        return;
    }
    let w = ui.available_width();
    ui.allocate_ui_with_layout(egui::vec2(w, ROW_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_size(egui::vec2(w, ROW_H));
        let clip = ui.clip_rect();
        ui.set_clip_rect(clip.intersect(egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), clip.y_range())));
        ui.add_enabled_ui(enabled, |ui| {
            if let Some(label) = label {
                ui.allocate_ui_with_layout(egui::vec2(LABEL_W, ROW_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_width(LABEL_W);
                    if !label.is_empty() {
                        ui.add(egui::Label::new(egui::RichText::new(crate::tr(label)).size(lr::SMALL_SIZE).color(lr::TEXT_DIM())).truncate());
                    }
                });
            }
            add(ui);
        });
    });
}

/// Width of every drop-down list of the export dialog (format, size, resizing): one column edge.
const COMBO_W: f32 = 160.0;

/// Most values a choice shows as segments; more than that is a drop-down list (every
/// choice of more than three values is a menu).
const MAX_SEGMENTS: usize = 3;

/// Up to [`MAX_SEGMENTS`] values as segments when they fit into the row, otherwise a drop-down list (same choice, same
/// tooltips).
pub(crate) fn choice<T: PartialEq + Clone>(ui: &mut egui::Ui, id: &str, value: &mut T, options: &[(T, &str)], tips: &[&str]) -> bool {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text: f32 = options.iter().map(|(_, l)| ui.painter().layout_no_wrap(crate::tr(l).to_string(), font.clone(), lr::TEXT()).size().x).sum();
    // the usual padding, a narrower one before the row turns into a list
    for pad in [8.0, 5.0] {
        if options.len() <= MAX_SEGMENTS && text + 2.0 * pad * options.len() as f32 <= ui.available_width() - 2.0 {
            return lr::segmented_tips_full(ui, value, options, tips, pad);
        }
    }
    let shown = options.iter().find(|(v, _)| v == value).map(|(_, l)| crate::tr(l).to_string()).unwrap_or_default();
    let mut changed = false;
    crate::lr::combo(id).selected_text(shown).width((ui.available_width() - 6.0).max(80.0)).show_ui(ui, |ui| {
        for (i, (v, l)) in options.iter().enumerate() {
            let r = ui.selectable_label(value == v, crate::tr(l));
            if let Some(t) = tips.get(i).filter(|t| !t.is_empty()) {
                lr::hover_tip(ui, &r, t);
            }
            if r.clicked() && value != v {
                *value = v.clone();
                changed = true;
            }
        }
    });
    changed
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Jpeg,
    Jxl,
    Webp,
    Tiff,
    Png,
    Dng,
    Linear,
    Exr,
    Original,
}

impl App {
    /// All groups one below the other (the content check of the tests). Returns: the images that "Export" would take.
    #[cfg(test)]
    pub(crate) fn export_controls(&mut self, ui: &mut egui::Ui) -> Vec<usize> {
        let (items, unreachable) = self.export_scope_items(self.export_scope_choices().1);
        let scope = self.export_scope_facts(ui, items, unreachable);
        self.export_pair_row(ui, &scope.items);
        self.export_format_rows(ui, &scope);
        self.export_format_more_rows(ui, &scope);
        self.export_size_rows(ui, &scope);
        self.export_size_more_rows(ui, &scope);
        self.export_metadata_rows(ui, &scope);
        self.export_metadata_more_rows(ui, &scope);
        self.export_foveon_row(ui, &scope);
        self.export_where_rows(ui, false);
        self.export_subfolder_rows(ui);
        self.export_after_rows(ui);
        scope.items
    }

    /// The choices of "Umfang" (0 this photo/selection, 1 filtered – only when a filter hides photos –, 2 all) and the
    /// valid current one. Shared by the window and the fach Export.
    pub(crate) fn export_scope_choices(&self) -> (Vec<(usize, String)>, usize) {
        let sel = self.selection().len();
        let visible = self.visible().len();
        let all = self.entries.len();
        // photos set aside are not counted (nor exported) by "Gefilterte" and "Alle" (sequence_scope.rs)
        let (shown_n, all_n) = (self.without_aside(self.visible()).len(), self.without_aside((0..all).collect()).len());
        let mut options: Vec<(usize, String)> = vec![(0, if sel > 1 { crate::trf!("Auswahl · {a}", a = sel) } else { crate::tr("Dieses Foto").into() })];
        if visible != all {
            options.push((1, crate::trf!("Gefilterte · {a}", a = shown_n)));
        }
        options.push((2, crate::trf!("Alle · {a}", a = all_n)));
        let mut scope = self.export_scope.min(2);
        if scope == 1 && visible == all {
            scope = 0;
        }
        (options, scope)
    }

    /// The photos of a scope; originals on an unreachable location are left out (the previews are only for viewing),
    /// their number comes second.
    pub(crate) fn export_scope_items(&self, scope: usize) -> (Vec<usize>, usize) {
        let items: Vec<usize> = match scope {
            1 => self.without_aside(self.visible()),
            2 => self.without_aside((0..self.entries.len()).collect()),
            // without a selection: the active photo (grid cursor, open photo)
            _ => Some(self.selection()).filter(|s| !s.is_empty()).or_else(|| self.active_entry().map(|i| vec![i])).unwrap_or_default(),
        };
        let unreachable = items.iter().filter(|&&i| self.entries[i].state == 2).count();
        (items.into_iter().filter(|&i| self.entries[i].state != 2).collect(), unreachable)
    }

    /// What the photos `items` allow (formats, HDR, Foveon). The chosen format stays, also when it does not fit them
    /// ([`Scope::misfit`]).
    pub(crate) fn export_scope_facts(&mut self, ui: &egui::Ui, items: Vec<usize>, unreachable: usize) -> Scope {
        let x3f_only = !items.is_empty() && items.iter().all(|&i| image_kind::of(&self.entries[i].path) == image_kind::ImageKind::Foveon);
        let has_x3f = items.iter().any(|&i| image_kind::of(&self.entries[i].path) == image_kind::ImageKind::Foveon);
        // HDR on for one of the photos that gets a gain map (`rawdev::export::hdr_source`): merged HDR photos, finished
        // images whose file has a gain map (a cheap look at its metadata; a finished image without HDR data gets none,
        // also with HDR switched on by hand) and, with the setting "HDR-Leuchtkraft automatisch an", every RAW and X3F
        let hdr_default = develop::HdrOutput::default_on();
        let has_hdr = |items: &[usize]| {
            let mut finished_looked = 0;
            items.iter().any(|&i| {
                let e = &self.entries[i];
                let kind = image_kind::of(&e.path);
                let film = e.settings.film.is_active();
                if library::merge::is_virtual_path(&e.path) {
                    return e.settings.hdr.is_on(true, film);
                }
                if kind == image_kind::ImageKind::Done {
                    // (at most this many files looked at per selection: a large selection is not read through)
                    finished_looked += 1;
                    return finished_looked <= 64 && e.settings.hdr.is_on(true, film) && library::imageio_common::may_have_gain_map(&e.path);
                }
                e.settings.hdr.is_on(hdr_default && matches!(kind, image_kind::ImageKind::Raw | image_kind::ImageKind::Foveon), film)
            })
        };
        // the HDR option starts as the photos are: on when one gets a gain map (again for every other selection and
        // settings state; the answer is kept per state – the files are looked at once, not every frame)
        let has_hdr = {
            let key = egui::Id::unique("export-hdr-preset");
            let sig = items.iter().fold(items.len() as u64, |h, &i| {
                let hdr = &self.entries[i].settings.hdr;
                h.wrapping_mul(31).wrapping_add(i as u64).wrapping_mul(7).wrapping_add(hdr.on.map_or(2, u64::from))
            });
            match ui.data(|d| d.get_temp::<(u64, bool)>(key)) {
                Some((k, v)) if k == sig => v,
                _ => {
                    let v = has_hdr(&items);
                    ui.data_mut(|d| d.insert_temp(key, (sig, v)));
                    self.export_gain_map = v;
                    v
                }
            }
        };
        // scene-linear formats (TIFF 32 bit, OpenEXR, linear DNG) for every developable RAW: Sigma X3F and the
        // other cameras; the camera-profile DNG and the sensor layers stay Sigma only
        let raw_ok = !items.is_empty() && items.iter().all(|&i| matches!(engine::image_kind::of(&self.entries[i].path), engine::image_kind::ImageKind::Foveon | engine::image_kind::ImageKind::Raw));
        let misfit = if items.is_empty() || self.export_original { None } else { crate::export_fit::misfit(self.export_format, raw_ok, x3f_only) };
        let finished = self.export_format.is_finished_image() && !self.export_original;
        Scope { items, unreachable, has_x3f, x3f_only, raw_ok, has_hdr, finished, misfit }
    }

    /// The kind of the current format (the format menu's entry).
    fn export_kind(&self) -> Kind {
        match self.export_format {
            _ if self.export_original => Kind::Original,
            Format::Jpeg { .. } => Kind::Jpeg,
            Format::Jxl { .. } => Kind::Jxl,
            Format::Webp { .. } => Kind::Webp,
            Format::Tiff16 | Format::TiffFloat | Format::RawLayers => Kind::Tiff,
            Format::Png16 => Kind::Png,
            Format::DngProfiles => Kind::Dng,
            Format::Dng => Kind::Linear,
            Format::Exr { .. } => Kind::Exr,
        }
    }

    /// Group "Format", stage 2: the format menu (to share, lossless, to edit further, unchanged), the rows of that
    /// format (quality, bit depth, compression) and the colour space. Rows that do not apply are left out (window) or
    /// greyed out. The rare rows are [`Self::export_format_more_rows`].
    pub(crate) fn export_format_rows(&mut self, ui: &mut egui::Ui, s: &Scope) {
        let (x3f_only, raw_ok) = (s.x3f_only, s.raw_ok);
        let mut kind = self.export_kind();
        // the menu, one entry per kind of file; the entry "Raw" stands for the files to edit further (the
        // camera-profile DNG of Sigma photos, the linear DNG, OpenEXR), chosen in the row "Art" below it
        let further = matches!(kind, Kind::Dng | Kind::Linear | Kind::Exr);
        let mut menu_kind = if further { Kind::Linear } else { kind };
        let mut kinds = vec![(Kind::Jpeg, "JPEG"), (Kind::Tiff, "TIFF"), (Kind::Png, "PNG"), (Kind::Webp, "WebP"), (Kind::Jxl, "JPEG XL")];
        // (a chosen kind stays in its list also when it does not fit the photos)
        if raw_ok || x3f_only || further {
            kinds.push((Kind::Linear, "Raw (DNG, EXR)"));
        }
        kinds.push((Kind::Original, "Original"));
        let tips: Vec<&str> = kinds.iter().map(|(k, _)| if *k == Kind::Linear { "Zum Weiterbearbeiten: DNG oder OpenEXR" } else { self.export_kind_tip(*k, x3f_only) }).collect();
        row(ui, "Format", |ui| {
            choice(ui, "export-format", &mut menu_kind, &kinds, &tips);
        });
        kind = match menu_kind {
            Kind::Linear if further => kind,
            // a Sigma photo starts with the camera-profile DNG (its own colour mode)
            Kind::Linear if x3f_only => Kind::Dng,
            k => k,
        };
        if matches!(kind, Kind::Dng | Kind::Linear | Kind::Exr) {
            let mut kinds = Vec::new();
            if x3f_only || kind == Kind::Dng {
                kinds.push((Kind::Dng, crate::tr("DNG Kameraprofil")));
            }
            kinds.push((Kind::Linear, crate::tr("Lineares DNG")));
            if raw_ok || kind == Kind::Exr {
                kinds.push((Kind::Exr, "OpenEXR"));
            }
            let tips: Vec<&str> = kinds.iter().map(|(k, _)| self.export_kind_tip(*k, x3f_only)).collect();
            row(ui, "Art", |ui| {
                choice(ui, "export-raw-kind", &mut kind, &kinds, &tips);
            });
        }
        self.export_original = kind == Kind::Original;
        let before_options = self.export_options.clone();
        self.export_format = match kind {
            Kind::Jpeg => Format::Jpeg {
                quality: match self.export_format {
                    Format::Jpeg { quality } => quality,
                    _ => 92,
                },
            },
            Kind::Jxl => match self.export_format {
                f @ Format::Jxl { .. } => f,
                _ => Format::JXL_DEFAULT,
            },
            Kind::Webp => match self.export_format {
                f @ Format::Webp { .. } => f,
                _ => Format::WEBP_DEFAULT,
            },
            Kind::Tiff => match self.export_format {
                Format::TiffFloat | Format::RawLayers => self.export_format,
                _ => Format::Tiff16,
            },
            Kind::Png => Format::Png16,
            Kind::Dng => Format::DngProfiles,
            Kind::Linear => Format::Dng,
            Kind::Exr => match self.export_format {
                Format::Exr { half } => Format::Exr { half },
                _ => Format::Exr { half: true },
            },
            // the format stays for the next time; it does not apply to the originals
            Kind::Original => self.export_format,
        };
        self.export_format_details(ui, kind, x3f_only, raw_ok);
        if self.export_options != before_options {
            self.export_save_options();
        }

        // ── Colour space: of the finished image, of the scene-linear formats, otherwise not applicable
        let finished = self.export_format.is_finished_image() && !self.export_original;
        if self.export_format.is_scene_linear() && !self.export_original {
            let before = self.export_options.linear_space;
            row(ui, "Farbraum", |ui| {
                use graineo_color::LinearSpace as L;
                choice(ui, "export-linear-space", &mut self.export_options.linear_space, &[(L::Rec2020, "Rec. 2020 linear"), (L::AcesCg, "ACEScg"), (L::ProPhoto, "ProPhoto linear")], &[]);
            });
            if self.export_options.linear_space != before {
                self.export_save_options();
            }
        } else {
            let before = self.export_color_space;
            row_if(ui, "Farbraum", finished, |ui| {
                choice(
                    ui,
                    "export-color-space",
                    &mut self.export_color_space,
                    &[(Space::Srgb, "sRGB"), (Space::DisplayP3, "Display P3"), (Space::AdobeRgb, "Adobe RGB"), (Space::ProPhotoRgb, "ProPhoto")],
                    &[
                        crate::tr("Für Web, E-Mail, Handy und fast alle Programme."),
                        crate::tr("Kräftigere Farben auf Apple-Bildschirmen; ohne Farbmanagement etwas flau."),
                        crate::tr("Für Druckereien und Labore, die Adobe RGB verlangen."),
                        crate::tr("Größter Farbraum zum Weiterbearbeiten, am besten als TIFF 16 Bit."),
                    ],
                );
            });
            if self.export_color_space != before {
                if let Ok(v) = serde_json::to_value(self.export_color_space) {
                    library::settings::set("exportColorSpace", v);
                }
            }
        }
    }

    /// Tooltip of a kind of file in the format menu (German key).
    fn export_kind_tip(&self, k: Kind, x3f_only: bool) -> &'static str {
        let mono = self.settings().is_some_and(|s| s.monochrome);
        match k {
            Kind::Jpeg => "Fertiges Bild zum Teilen, für Web und Handy.",
            Kind::Jxl => "JPEG XL (.jxl): kleiner als JPEG bei gleicher Qualität, auch verlustfrei und mit 16 Bit",
            Kind::Webp => "WebP (.webp): kleiner als JPEG, für Webseiten; 8 Bit, auch verlustfrei",
            Kind::Tiff | Kind::Png => "Fertiges Bild ohne Verlust, für Druck und Bildbearbeitung.",
            Kind::Dng if mono => "Foveon-Schwarzweiß als Raw; deine Regler kommen als XMP mit.",
            Kind::Dng => "Raw mit dem Farbmodus der Kamera als Kameraprofil; deine Regler kommen als XMP mit.",
            Kind::Linear if !x3f_only => "Lineares DNG aus graineos Entwicklung: Kamerawerte ohne Tonkurve, nichts beschnitten, auch Lichter über Weiß bleiben erhalten.",
            Kind::Linear => "Raw aus graineos eigener Entwicklung, ohne Sigma-Profile.",
            Kind::Exr => "Szenenlinear ohne Tonkurve, nichts beschnitten.",
            Kind::Original => "Die Datei unverändert, geprüft kopiert (SHA-256); nichts wird überschrieben.",
        }
    }

    fn export_save_options(&self) {
        if let Ok(v) = serde_json::to_value(&self.export_options) {
            library::settings::set("exportOptions", v);
        }
    }

    /// Does group "Format" have rare rows ([`Self::export_format_more_rows`])?
    pub(crate) fn export_format_has_more(&self, s: &Scope) -> bool {
        s.finished || self.export_original || (self.export_format.is_scene_linear() && s.has_x3f) || (self.export_format == Format::Dng && s.x3f_only)
    }

    /// Group "Format", stage 3 ("Mehr …"): lossless (JPEG XL, WebP), the HDR gain map, the colour of the linear
    /// formats of Sigma photos, the print border, what goes with a raw or an original.
    pub(crate) fn export_format_more_rows(&mut self, ui: &mut egui::Ui, s: &Scope) {
        let before = self.export_options.clone();
        match self.export_format {
            Format::Jxl { quality, mut lossless, bits16 } if !self.export_original => {
                row(ui, "Kompression", |ui| {
                    choice(ui, "export-jxl-lossless", &mut lossless, &[(false, crate::tr("verlustbehaftet")), (true, crate::tr("verlustfrei"))], &[]);
                });
                self.export_format = Format::Jxl { quality, lossless, bits16 };
            }
            Format::Webp { quality, mut lossless } if !self.export_original => {
                row(ui, "Verlustfrei", |ui| {
                    crate::lr::switch(ui, &mut lossless);
                });
                self.export_format = Format::Webp { quality, lossless };
            }
            Format::Jpeg { .. } if !self.export_original => self.export_hdr_row(ui, s.has_hdr),
            Format::Dng if s.x3f_only && !self.export_original => {
                row(ui, "", |ui| {
                    lr::switch_text(ui, &mut self.export_options.dng_embed_original, crate::tr("Original-X3F einbetten"));
                });
            }
            _ => {}
        }
        if self.export_original {
            // the one hint that explains a decision: the originals are copied as they are
            row(ui, "", |ui| {
                let r = ui.add(egui::Label::new(egui::RichText::new(crate::tr("Unverändert, geprüft kopiert (SHA-256)")).small().color(lr::TEXT_DIM())).truncate());
                lr::hover_tip(ui, &r, crate::tr("Die Datei unverändert, geprüft kopiert (SHA-256); nichts wird überschrieben."));
            });
            // the camera JPEG of a pair: row "Bei Paaren" (export_pairs.rs)
            row(ui, "", |ui| {
                let r = lr::switch_text(ui, &mut self.export_original_sidecars, crate::tr("XMP-Begleitdatei"));
                lr::hover_tip(ui, &r, crate::tr("Begleitdatei (XMP) mit Bewertung und Entwicklung"));
            });
        }
        // ── Colour of the scene-linear formats of Sigma photos: with the colour mode or camera matrix only
        let on = self.export_format.is_scene_linear() && !self.export_original && s.has_x3f;
        row_if(ui, "Farbe", on, |ui| {
            choice(
                ui,
                "export-camera-matrix",
                &mut self.export_options.camera_matrix_only,
                &[(false, crate::tr("Mit Farbmodus")), (true, crate::tr("Nur Kameramatrix"))],
                &[crate::tr("Farbe wie im gewählten Farbmodus der Entwicklung"), crate::tr("Kalibrierte Kamerafarbe ohne den Look des Farbmodus")],
            );
        });
        row_if(ui, "Abzug", s.finished, |ui| {
            let r = lr::switch_text(ui, &mut self.export_as_print, crate::tr("Papier- und Filmrand mitnehmen"));
            lr::hover_tip(ui, &r, crate::tr("Papier- und Filmrand aus dem Filmlabor mitnehmen"));
        });
        if self.export_options != before {
            self.export_save_options();
        }
    }

    /// Group "Größe", stage 2: measure (menu), its value and the result, output sharpening (finished images only).
    /// The rare rows (resampling filter, file size limit) are [`Self::export_size_more_rows`].
    pub(crate) fn export_size_rows(&mut self, ui: &mut egui::Ui, s: &Scope) {
        self.export_size_row(ui, s);
        self.export_sharpen_rows(ui, s.finished);
    }

    /// Group "Größe", stage 3 ("Mehr …"): the resampling filter and the file size limit.
    pub(crate) fn export_size_more_rows(&mut self, ui: &mut egui::Ui, s: &Scope) {
        self.export_resize_row(ui, s.finished);
        self.export_file_size_row(ui, s.finished);
    }

    /// Group "Metadaten", stage 2: the level (none, shooting data, all) and GPS.
    pub(crate) fn export_metadata_rows(&mut self, ui: &mut egui::Ui, s: &Scope) {
        let before = self.export_options.clone();
        row_wide_if(ui, s.finished, |ui| {
            use develop::export::Metadata as M;
            choice(
                ui,
                "export-metadata",
                &mut self.export_options.metadata,
                &[(M::None, crate::tr("Keine")), (M::Shooting, crate::tr("Aufnahmedaten")), (M::All, crate::tr("Alles"))],
                &[
                    crate::tr("Keine Metadaten: nur Bild und Farbprofil"),
                    crate::tr("Aufnahmedaten: Kamera, Objektiv, Blende, Zeit, ISO, Datum, Urheber, Copyright"),
                    crate::tr("Alles: zusätzlich Titel, Beschreibung, Stichwörter, Sterne, Etikett"),
                ],
            );
        });
        let metadata = s.finished && self.export_options.metadata != develop::export::Metadata::None;
        row_wide_if(ui, metadata, |ui| {
            let r = lr::switch_text(ui, &mut self.export_options.gps, crate::tr("GPS mitschreiben"));
            lr::hover_tip(ui, &r, crate::tr("Nur wenn das Original einen Standort hat"));
        });
        if self.export_options != before {
            self.export_save_options();
        }
    }

    /// Group "Metadaten", stage 3 ("Mehr …"): keywords (parent terms in dc:subject, the hierarchy optional; never
    /// personal ones).
    pub(crate) fn export_metadata_more_rows(&mut self, ui: &mut egui::Ui, s: &Scope) {
        let personal = s.finished && self.export_options.metadata == develop::export::Metadata::All;
        row_if(ui, "Stichwörter", personal, |ui| crate::keyword_export::controls(ui, personal));
    }

    /// Group "Foveon": quality of the Sigma development (only with X3F among finished images).
    pub(crate) fn export_foveon_row(&mut self, ui: &mut egui::Ui, s: &Scope) {
        row_wide_if(ui, s.has_x3f && s.finished, |ui| {
            choice(
                ui,
                "export-engine",
                &mut self.export_engine,
                &[(Engine::Spp, crate::tr("Beste Qualität")), (Engine::Own, crate::tr("Entwurf (schnell)"))],
                &[
                    crate::tr("Volle Foveon-Verarbeitung wie in der Vorschau, etwa 1–3 s je Foto."),
                    crate::tr("Entwurf: ohne Foveon-Schärfung und ohne erweiterte Rauschminderung, etwas weicher, etwa 1 s je Foto."),
                ],
            );
        });
    }

    /// The rows below "Format": quality, bit depth, compression of the chosen format; only the rows the format has,
    /// without empty rows. The rare rows (lossless, HDR, …) are [`Self::export_format_more_rows`].
    fn export_format_details(&mut self, ui: &mut egui::Ui, kind: Kind, x3f_only: bool, raw_ok: bool) {
        // the estimated size of one file, shown beside the quality (the window computes it before drawing)
        let note = self.export_window.size_note.clone();
        match kind {
            Kind::Jpeg => {
                if let Format::Jpeg { quality } = self.export_format {
                    let mut v = quality;
                    row(ui, "Qualität", |ui| quality_slider(ui, &mut v, note.as_deref()));
                    self.export_format = Format::Jpeg { quality: v };
                }
            }
            Kind::Jxl => {
                if let Format::Jxl { quality, lossless, mut bits16 } = self.export_format {
                    let mut q = quality;
                    if lossless {
                        row(ui, "Bit-Tiefe", |ui| {
                            choice(ui, "export-jxl-bits", &mut bits16, &[(false, crate::tr("8 Bit")), (true, crate::tr("16 Bit"))], &[]);
                        });
                    } else {
                        row(ui, "Qualität", |ui| quality_slider(ui, &mut q, note.as_deref()));
                    }
                    self.export_format = Format::Jxl { quality: q, lossless, bits16 };
                }
            }
            Kind::Webp => {
                if let Format::Webp { quality, lossless } = self.export_format {
                    let mut q = quality;
                    if !lossless {
                        row(ui, "Qualität", |ui| quality_slider_with(ui, &mut q, 90.0, note.as_deref()));
                    }
                    self.export_format = Format::Webp { quality: q, lossless };
                }
            }
            Kind::Tiff => {
                #[derive(Clone, Copy, PartialEq)]
                enum Depth {
                    B16,
                    Float,
                    Layers,
                }
                let mut d = match self.export_format {
                    Format::TiffFloat => Depth::Float,
                    Format::RawLayers => Depth::Layers,
                    _ => Depth::B16,
                };
                let mut depths = vec![(Depth::B16, crate::tr("16 Bit"))];
                if raw_ok || d == Depth::Float {
                    depths.push((Depth::Float, crate::tr("32 Bit linear")));
                }
                if x3f_only || d == Depth::Layers {
                    depths.push((Depth::Layers, crate::tr("Sensorschichten (unbearbeitet)")));
                }
                row(ui, "Bit-Tiefe", |ui| {
                    choice(ui, "export-tiff-depth", &mut d, &depths, &[]);
                });
                self.export_format = match d {
                    Depth::Float => Format::TiffFloat,
                    Depth::Layers => Format::RawLayers,
                    Depth::B16 => Format::Tiff16,
                };
                row(ui, "Kompression", |ui| {
                    use develop::tiffw::Compression as C;
                    choice(ui, "export-tiff-compression", &mut self.export_options.tiff_compression, &[(C::None, crate::tr("keine")), (C::Deflate, "ZIP"), (C::Lzw, "LZW")], &[]);
                });
            }
            Kind::Exr => {
                let mut half = matches!(self.export_format, Format::Exr { half: true });
                row(ui, "Bit-Tiefe", |ui| {
                    choice(ui, "export-exr-depth", &mut half, &[(true, crate::tr("16 Bit (half)")), (false, crate::tr("32 Bit"))], &[]);
                });
                self.export_format = Format::Exr { half };
            }
            Kind::Linear => {
                row(ui, "Bit-Tiefe", |ui| {
                    choice(ui, "export-dng-depth", &mut self.export_options.dng_float, &[(false, crate::tr("16 Bit")), (true, crate::tr("32 Bit Gleitkomma"))], &[]);
                });
            }
            Kind::Original | Kind::Png | Kind::Dng => {}
        }
    }

    /// Row "HDR": Aus | Gain-Map, shown only for JPEG; greyed unless sRGB/Display P3 and a photo has HDR on, and with
    /// "Dateigröße begrenzen" (the gain map is then left out; the tooltip says so).
    fn export_hdr_row(&mut self, ui: &mut egui::Ui, has_hdr: bool) {
        let limited = self.export_options.file_size_limit.for_format(self.export_format).is_some();
        let on = has_hdr && matches!(self.export_color_space, Space::Srgb | Space::DisplayP3) && !limited;
        let row_top = ui.cursor().top();
        row_if(ui, crate::tr("HDR"), on, |ui| {
            choice(ui, "export-hdr", &mut self.export_gain_map, &[(false, "Aus"), (true, "Gain-Map")], &["", "Nur JPEG, sRGB oder Display P3"]);
        });
        if has_hdr && limited {
            let r = egui::Rect::from_min_max(egui::pos2(ui.max_rect().left(), row_top), egui::pos2(ui.max_rect().right(), ui.cursor().top()));
            let r = ui.interact(r, ui.id().with("export-hdr-locked"), egui::Sense::hover());
            lr::hover_tip(ui, &r, crate::tr("Mit begrenzter Dateigröße ohne HDR-Gain-Map"));
        }
    }

    /// Row "Dateigröße": switch, maximum size and unit (KB/MB); only for the lossy formats JPEG, JPEG XL and WebP,
    /// otherwise greyed out with the reason in the tooltip. The export then searches the highest quality that fits and
    /// makes the photo smaller in steps when even the lowest quality is too large (`export_size_limit`).
    fn export_file_size_row(&mut self, ui: &mut egui::Ui, finished: bool) {
        use develop::size_fit::SizeUnit;
        let lossy = finished && develop::size_fit::supports(self.export_format);
        let before = self.export_options.file_size_limit;
        let row_top = ui.cursor().top();
        row_if(ui, crate::tr("Dateigröße"), lossy, |ui| {
            let limit = &mut self.export_options.file_size_limit;
            let r = lr::switch_text(ui, &mut limit.on, crate::tr("begrenzen"));
            lr::hover_tip(ui, &r, crate::tr("Höchste Qualität, bei der die Datei samt Metadaten unter die Grenze passt; reicht das nicht, wird das Foto verkleinert"));
            ui.add_space(4.0);
            ui.add_enabled_ui(limit.on, |ui| {
                let (range, speed, decimals) = match limit.unit {
                    SizeUnit::Kb => (10.0..=100_000.0, 5.0, 0),
                    SizeUnit::Mb => (0.01..=100.0, 0.05, 2),
                };
                lr::text_field(ui, lr::localized(egui::DragValue::new(&mut limit.amount).range(range).clamp_existing_to_range(false).speed(speed).max_decimals(decimals)));
                let old = limit.unit;
                if lr::segmented_tips(ui, &mut limit.unit, &[(SizeUnit::Kb, "KB"), (SizeUnit::Mb, "MB")], &[], 8.0) && limit.unit != old {
                    // the same size in the other unit
                    limit.amount = match limit.unit {
                        SizeUnit::Kb => (limit.amount * 1000.0).round(),
                        SizeUnit::Mb => ((limit.amount / 1000.0) * 100.0).round() / 100.0,
                    }
                    .max(match limit.unit {
                        SizeUnit::Kb => 10.0,
                        SizeUnit::Mb => 0.01,
                    });
                }
            });
        });
        if !lossy {
            // greyed out: say why (a disabled widget reports no hover, so a hover area over the row)
            let r = egui::Rect::from_min_max(egui::pos2(ui.max_rect().left(), row_top), egui::pos2(ui.max_rect().right(), ui.cursor().top()));
            let r = ui.interact(r, ui.id().with("export-file-size-locked"), egui::Sense::hover());
            lr::hover_tip(ui, &r, crate::tr("Nur für JPEG sowie JPEG XL und WebP mit Verlust"));
        }
        if self.export_options.file_size_limit != before {
            if let Ok(v) = serde_json::to_value(&self.export_options) {
                library::settings::set("exportOptions", v);
            }
        }
    }

    /// Rows "Maß" (original, long or short edge, frame, megapixels, twice the size) and its value with the result
    /// ("ergibt 2048 × 1365 px" at the first photo); at the original size the result per photo ("je Foto … – …").
    fn export_size_row(&mut self, ui: &mut egui::Ui, s: &Scope) {
        #[derive(Clone, Copy, PartialEq)]
        enum G {
            Full,
            Long,
            Short,
            /// "Rahmen": width and height (fixed, or turning with the photo)
            Frame,
            Mp,
            /// "2×": twice the width and height (excludes shrinking)
            Double,
        }
        let before = (self.export_limit_size, self.export_size, self.export_upscale);
        let mut g = match (self.export_limit_size, self.export_size) {
            _ if self.export_upscale => G::Double,
            (false, _) => G::Full,
            (_, OutputSize::LongEdge(_)) => G::Long,
            (_, OutputSize::ShortEdge(_)) => G::Short,
            (_, OutputSize::FixedBox { .. } | OutputSize::BoundingBox { .. }) => G::Frame,
            (_, OutputSize::Megapixel(_)) => G::Mp,
        };
        let old = g;
        row_if(ui, crate::tr("Maß"), s.finished, |ui| {
            choice(
                ui,
                "export-size-kind",
                &mut g,
                &[(G::Full, crate::tr("Original")), (G::Long, crate::tr("Lange Kante")), (G::Short, crate::tr("Kurze Kante")), (G::Frame, crate::tr("Rahmen")), (G::Mp, crate::tr("Megapixel")), (G::Double, "2×")],
                &[
                    crate::tr("Volle Auflösung"),
                    crate::tr("Lange Kante: Hoch- wie Querformat; kleinere Fotos werden nicht vergrößert."),
                    crate::tr("Kurze Kante: Hoch- wie Querformat; kleinere Fotos werden nicht vergrößert."),
                    crate::tr("Breite und Höhe als Rahmen; kleinere Fotos werden nicht vergrößert."),
                    crate::tr("Megapixel"),
                    crate::tr("Doppelte Breite und Höhe: Lanczos in linearem Licht ohne Überschwinger, die Ausgabeschärfung danach; höchstens 200 MP"),
                ],
            );
        });
        if g != old {
            self.export_upscale = g == G::Double;
            self.export_limit_size = !matches!(g, G::Full | G::Double);
            match g {
                G::Long if !matches!(self.export_size, OutputSize::LongEdge(_)) => self.export_size = OutputSize::LongEdge(2048),
                G::Short if !matches!(self.export_size, OutputSize::ShortEdge(_)) => self.export_size = OutputSize::ShortEdge(1080),
                G::Frame if !matches!(self.export_size, OutputSize::FixedBox { .. } | OutputSize::BoundingBox { .. }) => self.export_size = OutputSize::FixedBox { width: 1920, height: 1080 },
                G::Mp if !matches!(self.export_size, OutputSize::Megapixel(_)) => self.export_size = OutputSize::Megapixel(12.0),
                _ => {}
            }
        }
        if !s.finished {
            return;
        }
        if self.export_limit_size {
            // the value and what it makes of the first photo
            let result = s.items.first().and_then(|&i| self.export_output_dims(i, true));
            row(ui, "", |ui| {
                let px = |ui: &mut egui::Ui, n: &mut u32| {
                    lr::text_field(ui, egui::DragValue::new(n).range(64..=30000).clamp_existing_to_range(false).speed(10.0));
                };
                match &mut self.export_size {
                    OutputSize::LongEdge(n) | OutputSize::ShortEdge(n) => {
                        px(ui, n);
                        ui.label(egui::RichText::new("px").color(lr::TEXT_DIM()));
                    }
                    OutputSize::BoundingBox { width, height } | OutputSize::FixedBox { width, height } => {
                        px(ui, width);
                        ui.label(egui::RichText::new("×").color(lr::TEXT_DIM()));
                        px(ui, height);
                    }
                    OutputSize::Megapixel(mp) => {
                        lr::text_field(ui, lr::localized(egui::DragValue::new(mp).range(0.5..=100.0).clamp_existing_to_range(false).speed(0.1).max_decimals(1)));
                        ui.label(egui::RichText::new("MP").color(lr::TEXT_DIM()));
                    }
                }
                if let Some((w, h)) = result {
                    lr::side_value(ui, crate::tr("ergibt"), &format!("{w} × {h}"), "px", crate::tr("Ausgabegröße des ersten Fotos"));
                }
            });
            if let OutputSize::BoundingBox { width, height } | OutputSize::FixedBox { width, height } = self.export_size {
                let mut turns = matches!(self.export_size, OutputSize::BoundingBox { .. });
                row(ui, "", |ui| {
                    let r = lr::switch_text(ui, &mut turns, crate::tr("Dreht mit dem Hochformat"));
                    lr::hover_tip(
                        ui,
                        &r,
                        if turns {
                            crate::tr("Der Rahmen dreht mit: die größere Zahl gilt für die lange Seite; kleinere Fotos werden nicht vergrößert.")
                        } else {
                            crate::tr("Fester Rahmen: Breite ist Breite, Höhe ist Höhe (Hochformat in 3840 × 2160 → 1440 × 2160); kleinere Fotos werden nicht vergrößert.")
                        },
                    );
                });
                self.export_size = if turns { OutputSize::BoundingBox { width, height } } else { OutputSize::FixedBox { width, height } };
            }
        } else {
            // full resolution or twice: the sizes the photos come out at (smallest … largest)
            let mut dims: Vec<(usize, usize)> = s.items.iter().take(300).filter_map(|&i| self.export_output_dims(i, true)).collect();
            dims.sort_by_key(|(w, h)| w * h);
            let text = match (dims.first(), dims.last()) {
                (Some(a), Some(b)) if a == b => format!("{} × {}", a.0, a.1),
                (Some(a), Some(b)) => format!("{} × {} … {} × {}", a.0, a.1, b.0, b.1),
                _ => "–".into(),
            };
            row(ui, crate::tr("Ergebnis"), |ui| {
                ui.label(egui::RichText::new(crate::tr("je Foto")).size(lr::SMALL_SIZE).color(lr::TEXT_DIM()));
                ui.label(egui::RichText::new(text).font(lr::semibold(13.0)).color(lr::TEXT_STRONG()));
            });
        }
        if (self.export_limit_size, self.export_size, self.export_upscale) != before {
            library::settings::set("exportUpscale", serde_json::Value::Bool(self.export_upscale));
            library::settings::set("exportLimitSize", serde_json::Value::Bool(self.export_limit_size));
            if let Ok(v) = serde_json::to_value(self.export_size) {
                library::settings::set("exportSize", v);
            }
        }
    }

    /// Row "Verkleinern": resampling filter (only acts when a size limit is set; otherwise greyed out, the row stays).
    fn export_resize_row(&mut self, ui: &mut egui::Ui, finished: bool) {
        use develop::resize::ResizeFilter as F;
        let before = self.export_resize;
        // also with "Dateigröße begrenzen": its search may make the photo smaller
        let shrinks = self.export_limit_size || self.export_options.file_size_limit.for_format(self.export_format).is_some();
        row_if(ui, crate::tr("Verkleinern"), finished && shrinks, |ui| {
            let name = |f: F| match f {
                F::Sharp => crate::tr("Scharf"),
                F::Balanced => crate::tr("Ausgewogen"),
                F::Soft => crate::tr("Weich"),
                F::Smooth => crate::tr("Glatt"),
            };
            let brief = |f: F| match f {
                F::Sharp => crate::tr("sehr scharf, kann an harten Kanten leicht saumen"),
                F::Balanced => crate::tr("fast so scharf, weniger Säume"),
                F::Soft => crate::tr("ruhiger, kaum Säume, mindert Moiré"),
                F::Smooth => crate::tr("sehr glatt, keine Säume, dämpft Moiré und Rauschen"),
            };
            let detail = |f: F| match f {
                F::Sharp => crate::tr("Lanczos, 3 Lappen (Fensterbreite 3 Pixel je Seite). Der bisherige Standard."),
                F::Balanced => crate::tr("Catmull-Rom, kubisch (B 0, C 0,5; Fensterbreite 2). Etwas weniger Überschwingen als Lanczos."),
                F::Soft => crate::tr("Hann-gefenstertes Sinc (Fensterbreite 3), in XnView und ImageMagick „Hanning“."),
                F::Smooth => crate::tr("Mitchell-Netravali, kubisch (B = C = 1/3; Fensterbreite 2). Kaum Überschwingen."),
            };
            let r = crate::lr::combo("export-resize").selected_text(name(self.export_resize)).width(COMBO_W).show_ui(ui, |ui| {
                for f in F::ALL {
                    let r = ui.selectable_value(&mut self.export_resize, f, format!("{} – {}", name(f), brief(f)));
                    lr::hover_tip(ui, &r, detail(f));
                }
            });
            lr::hover_tip(ui, &r.response, detail(self.export_resize));
        });
        if self.export_resize != before {
            library::settings::set("exportResize", serde_json::Value::String(self.export_resize.key().into()));
        }
    }

    /// Row "Schärfen": output sharpening as one choice of target and strength ("Bildschirm · Normal"); only for
    /// finished images.
    fn export_sharpen_rows(&mut self, ui: &mut egui::Ui, finished: bool) {
        use develop::output_sharpen::{Amount as A, Target as T};
        let before = self.export_sharpen;
        let target = |t: T| match t {
            T::Off => crate::tr("Aus"),
            T::Screen => crate::tr("Bildschirm"),
            T::PrintMatte => crate::tr("Druck matt"),
            T::PrintGlossy => crate::tr("Druck glänzend"),
        };
        let target_tip = |t: T| match t {
            T::Off => "",
            T::Screen => crate::tr("Nach dem Verkleinern auf die Ausgabegröße geschärft, Radius in Ausgabepixeln"),
            T::PrintMatte => crate::tr("Für Drucke auf mattem Papier: etwas größerer Radius, kräftiger"),
            T::PrintGlossy => crate::tr("Für Drucke auf glänzendem Papier: feiner Radius"),
        };
        // "Hoch" alone is the portrait orientation in the catalogue: own key, German text unchanged
        let amount = |a: A| match a {
            A::Low => crate::tr("Niedrig"),
            A::Standard => crate::tr("Normal"),
            A::High => crate::menu::i18n::german_or("Hoch", crate::tr("Hoch (Schärfe)")),
        };
        let name = |s: develop::output_sharpen::OutputSharpen| if s.is_off() { target(T::Off).to_string() } else { format!("{} · {}", target(s.target), amount(s.amount)) };
        row_if(ui, crate::tr("Schärfen"), finished, |ui| {
            let r = crate::lr::combo("export-sharpen").selected_text(name(self.export_sharpen)).width(COMBO_W.min(ui.available_width()).max(80.0)).show_ui(ui, |ui| {
                if ui.selectable_label(self.export_sharpen.is_off(), target(T::Off)).clicked() {
                    self.export_sharpen.target = T::Off;
                }
                for t in [T::Screen, T::PrintMatte, T::PrintGlossy] {
                    ui.label(egui::RichText::new(target(t).to_uppercase()).small().color(lr::SUBHEAD_LABEL()));
                    for a in [A::Low, A::Standard, A::High] {
                        let on = self.export_sharpen.target == t && self.export_sharpen.amount == a;
                        let r = ui.selectable_label(on, format!("{} · {}", target(t), amount(a)));
                        lr::hover_tip(ui, &r, target_tip(t));
                        if r.clicked() {
                            self.export_sharpen.target = t;
                            self.export_sharpen.amount = a;
                        }
                    }
                }
            });
            lr::hover_tip(ui, &r.response, crate::tr("Ausgabeschärfung"));
        });
        if self.export_sharpen != before {
            if let Ok(v) = serde_json::to_value(self.export_sharpen) {
                library::settings::set("exportSharpen", v);
            }
        }
    }

    /// Rows "Danach" (nothing, show the folder, open with …) and "Programm" (only with "open with"); the choice is
    /// remembered like the default in the preferences (`export_after.rs`).
    pub(crate) fn export_after_rows(&mut self, ui: &mut egui::Ui) {
        use crate::export_after::{After, AfterExport};
        const DIALOG: &str = "export-open-with";
        row_wide(ui, |ui| {
            if choice(ui, "export-after", &mut self.export_after.after, &AfterExport::options(), &AfterExport::tips()) {
                self.export_after.changed(ui.ctx(), DIALOG);
            }
        });
        let open_with = self.export_after.after == After::OpenWith;
        row_if(ui, crate::tr("Programm"), open_with, |ui| crate::export_after::program_controls(ui, &self.export_after, DIALOG, false));
        self.export_after.take_picked(DIALOG);
    }
}

/// Quality 60–100 for JPEG and JPEG XL (lossy): the slider of the settings and dialog rows (lr::settings_slider,
/// track and knob of the panels, value at the right; double-click: 92); `note`: the estimated file size beside it.
fn quality_slider(ui: &mut egui::Ui, v: &mut u8, note: Option<&str>) {
    quality_slider_with(ui, v, 92.0, note);
}

/// Quality 60–100; a double click resets to `default`.
fn quality_slider_with(ui: &mut egui::Ui, v: &mut u8, default: f64, note: Option<&str>) {
    let mut q = *v as f64;
    // the slider takes the room the note leaves (never under the note)
    let note_w = if note.is_some() { 74.0 } else { 0.0 };
    let w = (ui.available_width() - note_w - ui.spacing().item_spacing.x).clamp(120.0, 320.0);
    if crate::lr::settings_slider_w(ui, "export-quality", &mut q, 60.0..=100.0, default, 1.0, 0, "", w) {
        *v = q.round() as u8;
    }
    if let Some(n) = note {
        lr::side_value(ui, n, "", "", crate::tr("Geschätzte Größe einer Datei, an einer Probe des ersten Fotos"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Context, Pos2};

    /// The groups offer the photos of the scope; under `hide_unavailable` the rows of finished images (colour space,
    /// size, metadata …) are left out for the originals instead of greyed out, and come back for JPEG.
    #[test]
    fn rows_that_do_not_apply_are_left_out_in_the_window() {
        assert!(engine::env::var_os("GRAINEO_DATA_DIR").is_some());
        let dir = sysdirs::temp_dir().join(format!("graineo-export-layout-{}", sysdirs::process::id()));
        sysdirs::vfs::create_dir_all(&dir).unwrap();
        for i in 0..3 {
            image::RgbImage::from_pixel(64, 48, image::Rgb([90, 110, 120])).save(dir.join(format!("photo-{i}.png"))).unwrap();
        }
        let ctx = Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let _app_lock = crate::ui_test::app_lock();
        let mut a = App::new(&cc);
        a.open_folder_inner(dir.clone());
        assert_eq!(a.entries.len(), 3);
        a.export_scope = 2;
        let screen = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 1400.0));
        let measure = |a: &mut App, hide: bool| {
            let mut h = 0.0;
            let mut items = Vec::new();
            for _ in 0..2 {
                let _ = crate::ui_test::run(&ctx, egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                    let top = ui.cursor().top();
                    items = hide_unavailable(hide, || a.export_controls(ui));
                    h = ui.min_rect().bottom() - top;
                });
            }
            (items, h)
        };
        a.export_format = Format::Jpeg { quality: 92 };
        a.export_original = false;
        let (items, jpeg) = measure(&mut a, true);
        assert_eq!(items, vec![0, 1, 2]);
        a.export_original = true;
        let (_, original_hidden) = measure(&mut a, true);
        let (_, original_grey) = measure(&mut a, false);
        assert!(original_hidden + 4.0 * ROW_H < original_grey, "hidden {original_hidden} vs greyed {original_grey}");
        assert!(original_hidden < jpeg, "original {original_hidden} vs jpeg {jpeg}");
        drop(a);
        let _ = sysdirs::vfs::remove_dir_all(&dir);
    }
}
