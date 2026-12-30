//! The scene image of the colour chart dialog (`Job::ChartScene`): computed in the engine from the preview it holds,
//! measured on by the dialog of the interface (`chart_ui` of the app).

use crate::text::Text;

/// Longer edge of the measured image: the patches of a chart filling a third of the frame are still 30–40 px wide.
pub const EDGE: usize = 1400;

/// The scene image the dialog measures on (`Job::ChartScene`, runs in the engine): measured without the correction,
/// at most [`EDGE`] pixels on the long side, turned upright. `s`: the photo's settings without `chart` and film.
pub fn scene(previews: &crate::docs::Previews, cal: &develop::Calibration, s: &develop::Settings) -> Result<SceneImage, Text> {
    let s = s.effective().into_owned();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let (scene, camera) = if let Some(doc) = &previews.foreign {
            let st = doc.small(&s, EDGE);
            (doc.film_scene(&st, &s).0, doc.orientation)
        } else {
            let preview = match &previews.spp {
                Some(spp) if develop::Session::uses_spp(&s) => spp,
                _ => &previews.developed,
            };
            (preview.film_scene(cal, &s, EDGE).0, cal.orientation)
        };
        let up = develop::color_checker::upright(&scene, develop::geometry::quarters(&s, camera));
        SceneImage { width: up.width, height: up.height, data: up.data }
    }))
    .map_err(|_| crate::text!("Messbild konnte nicht berechnet werden"))
}

/// The scene image of the dialog as plain data (`JobResult::ChartScene`): linear camera RGB, upright.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SceneImage {
    pub width: usize,
    pub height: usize,
    /// three values per pixel
    pub data: Vec<f32>,
}

impl SceneImage {
    pub fn into_linear(self) -> develop::Linear {
        develop::Linear { width: self.width, height: self.height, data: self.data, detail: None, haze: None, toneq: None, fog: None, highlights: None, mono: false }
    }
}

