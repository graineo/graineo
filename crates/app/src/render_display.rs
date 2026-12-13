//! Pictures of the engine (`engine::pixels::Pixels`, also the parts of `engine::display_render::DisplayRender`) as
//! texture images of the interface.

/// A picture of the engine as a texture image (`Color32` is premultiplied RGBA like `Pixels`; one plain copy of the
/// bytes, since `Color32` is aligned to 4).
pub fn color_image(p: engine::pixels::Pixels) -> egui::ColorImage {
    let size = p.size;
    egui::ColorImage { size, source_size: egui::vec2(size[0] as f32, size[1] as f32), pixels: bytemuck::pod_collect_to_vec(&p.rgba) }
}

/// As [`color_image`] for a borrowed picture.
pub fn pixels_image(p: &engine::pixels::Pixels) -> egui::ColorImage {
    color_image(p.clone())
}

#[cfg(test)]
mod pixels_tests {
    use engine::pixels::Pixels;

    /// Through `Pixels` (and serde) a picture gives the same `ColorImage` as built directly.
    #[test]
    fn same_color_image_as_built_directly() {
        let rgb: Vec<u8> = (0..5 * 3 * 3).map(|i| (i * 17 % 256) as u8).collect();
        let p = Pixels::from_rgb([5, 3], &rgb);
        let p: Pixels = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(super::pixels_image(&p), egui::ColorImage::from_rgb([5, 3], &rgb));
        let colors = [egui::Color32::TRANSPARENT, egui::Color32::from_rgba_unmultiplied(200, 100, 50, 200)];
        let img = egui::ColorImage { size: [2, 1], source_size: egui::vec2(2.0, 1.0), pixels: colors.to_vec() };
        let p = Pixels { size: [2, 1], rgba: colors.iter().flat_map(|c| c.to_array()).collect() };
        assert_eq!(super::pixels_image(&p), img);
    }

    /// The display render's pictures give the textures the window built before (opaque RGB, clipping colours).
    #[test]
    fn display_render_pictures_as_textures() {
        let (w, h) = (6, 2);
        let rgb: Vec<u8> = (0..w * h * 3).map(|i| [0u8, 255, 128, 1][i % 4]).collect();
        let frame = develop::geometry::Frame::from_settings(&develop::Settings::default(), w, h, 1);
        let d = engine::display_render::DisplayRender::build(rgb.clone(), w, h, &frame, true, develop::reveal::Reveal::Off);
        assert_eq!(super::color_image(d.image), egui::ColorImage::from_rgb([w, h], &rgb));
        let clip = super::color_image(d.clip);
        for (p, c) in rgb.chunks_exact(3).zip(&clip.pixels) {
            let want = if p.iter().any(|&v| v >= 254) {
                egui::Color32::from_rgb(255, 40, 40)
            } else if p.iter().all(|&v| v <= 1) {
                egui::Color32::from_rgb(40, 90, 255)
            } else {
                egui::Color32::TRANSPARENT
            };
            assert_eq!(*c, want);
        }
    }
}
