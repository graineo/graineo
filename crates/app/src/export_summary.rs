//! Short names of what an export does ("JPEG 85 · 2048 px · sRGB"), the label of an order without a template, and the
//! test aid `GRAINEO_EXPORT_PANEL`. (Until 1.9.3 this file was the fach "Export"; the fach is gone: the window is
//! opened by the symbol in the head QUELLE and ⇧⌘E, the last exports are in the fach VERLAUF, what runs and waits is in
//! the fach Aktivität.)

use eframe::egui;

use develop::export::{Format, OutputSize};

use crate::export_templates as templates;
use crate::App;


/// Short name of a format: "JPEG 85", "TIFF 16 bit", "DNG" …
pub(crate) fn format_name(f: Format) -> String {
    match f {
        Format::Jpeg { quality } => format!("JPEG {quality}"),
        Format::Jxl { lossless: true, .. } => crate::trf!("JPEG XL {a}", a = crate::tr("verlustfrei")),
        Format::Jxl { quality, .. } => format!("JPEG XL {quality}"),
        Format::Webp { lossless: true, .. } => crate::trf!("WebP {a}", a = crate::tr("verlustfrei")),
        Format::Webp { quality, .. } => format!("WebP {quality}"),
        Format::Tiff16 => "TIFF 16 bit".into(),
        Format::TiffFloat => "TIFF 32 bit".into(),
        Format::Png16 => "PNG 16 bit".into(),
        Format::Exr { .. } => "OpenEXR".into(),
        Format::Dng => crate::tr("DNG linear").into(),
        Format::DngProfiles => "DNG".into(),
        Format::RawLayers => crate::tr("Sensorebenen").into(),
    }
}

fn size_name(s: OutputSize) -> String {
    match s {
        OutputSize::LongEdge(n) => format!("{n} px"),
        OutputSize::ShortEdge(n) => crate::trf!("kurze Kante {n} px", n = n),
        OutputSize::BoundingBox { width, height } | OutputSize::FixedBox { width, height } => format!("{width} × {height}"),
        OutputSize::Megapixel(m) => format!("{m} MP"),
    }
}

/// "JPEG 85 · 2048 px · sRGB" (only what is known; `original`: "Original").
pub(crate) fn summary(original: bool, format: Option<Format>, size: Option<OutputSize>, space: Option<graineo_color::Space>) -> String {
    if original {
        return crate::tr("Original").into();
    }
    let mut parts = Vec::new();
    if let Some(f) = format {
        parts.push(format_name(f));
    }
    if format.is_none_or(|f| f.is_finished_image()) {
        if let Some(s) = size {
            parts.push(size_name(s));
        }
        if let Some(c) = space {
            parts.push(c.name().to_string());
        }
    }
    parts.join(" · ")
}

impl App {
    /// The current export settings as one line (label of an order without a template).
    pub(crate) fn export_settings_summary(&self) -> String {
        let size = (self.export_limit_size && !self.export_upscale).then_some(self.export_size);
        summary(self.export_original, Some(self.export_format), size, Some(self.export_color_space))
    }
}

/// Test aid `GRAINEO_EXPORT_PANEL="scope=<0..2>@<s>;template=<name>@<s>;go@<s>;pause@<s>;resume@<s>;cancel@<s>"` (alias
/// `GRAINEO_EXPORT_QUEUE`, with `GRAINEO_DATA_DIR`): seconds after the first frame, choose the scope or a template (as
/// the window's cards do), press the export symbol of the head QUELLE (`go`, opens the window), pause/resume the queue,
/// cancel everything – the same ways as the clicks (screenshots of queue and history without mouse control).
pub(crate) fn test_step(app: &mut App, ctx: &egui::Context) {
    use std::sync::Mutex;
    static PLAN: Mutex<Option<(f64, Vec<(String, f64)>)>> = Mutex::new(None);
    let now = ctx.input(|i| i.time);
    let mut due = Vec::new();
    {
        let mut plan = PLAN.lock().unwrap_or_else(|e| e.into_inner());
        let (start, steps) = plan.get_or_insert_with(|| {
            let steps = if engine::env::var_os("GRAINEO_DATA_DIR").is_some() { engine::env::var("GRAINEO_EXPORT_PANEL").or_else(|_| engine::env::var("GRAINEO_EXPORT_QUEUE")).map(|v| parse_plan(&v)).unwrap_or_default() } else { Vec::new() };
            (now, steps)
        });
        if steps.is_empty() {
            return;
        }
        let t = now - *start;
        steps.retain(|(what, at)| {
            if *at <= t {
                due.push(what.clone());
                false
            } else {
                true
            }
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    for what in due {
        eprintln!("export-panel test: {what}");
        match what.as_str() {
            "go" => app.open_export(),
            "pause" => app.export_queue.set_paused(true),
            "resume" => {
                app.export_queue.set_paused(false);
                app.export_start_next();
            }
            "cancel" => app.export_queue.cancel_all(),
            other => {
                if let Some(n) = other.strip_prefix("scope=").and_then(|n| n.parse::<usize>().ok()) {
                    app.export_scope = n.min(2);
                } else if let Some(name) = other.strip_prefix("template=") {
                    let list = templates::load_all(&library::data_dir());
                    if let Some((_, t)) = list.into_iter().find(|(_, t)| t.name == name) {
                        app.export_choose_template(&t);
                    }
                }
            }
        }
    }
}

/// "go@3;pause@5" → [("go", 3.0), ("pause", 5.0)]; a step without "@" is due at once.
pub(crate) fn parse_plan(v: &str) -> Vec<(String, f64)> {
    v.split(';')
        .filter(|s| !s.trim().is_empty())
        .map(|s| match s.rsplit_once('@') {
            Some((what, at)) => (what.trim().to_string(), at.trim().parse().unwrap_or(0.0)),
            None => (s.trim().to_string(), 0.0),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries_name_what_a_template_sets() {
        assert_eq!(summary(false, Some(Format::Jpeg { quality: 85 }), Some(OutputSize::LongEdge(2048)), Some(graineo_color::Space::Srgb)), "JPEG 85 · 2048 px · sRGB");
        assert_eq!(summary(false, Some(Format::Dng), Some(OutputSize::LongEdge(2048)), Some(graineo_color::Space::Srgb)), crate::tr("DNG linear"), "size and colour space only for finished images");
        assert_eq!(summary(true, Some(Format::Tiff16), None, None), crate::tr("Original"));
    }

    #[test]
    fn plan_and_times() {
        assert_eq!(parse_plan("go@3; pause@5.5;cancel"), vec![("go".into(), 3.0), ("pause".into(), 5.5), ("cancel".into(), 0.0)]);
        assert_eq!(parse_plan("template=Web klein@2"), vec![("template=Web klein".into(), 2.0)]);
    }
}
