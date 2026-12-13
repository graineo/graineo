//! 8-bit RGB images of previews: the one quarter-turn rotation and the downscaling JPEG decode, shared by the library
//! (stored previews) and the engine (camera JPEGs, embedded previews).

use image::RgbImage;

/// Rotate an image clockwise by quarter turns (the one rotation of previews).
pub fn rotate(img: RgbImage, quarter: u8) -> RgbImage {
    match quarter % 4 {
        1 => image::imageops::rotate90(&img),
        2 => image::imageops::rotate180(&img),
        3 => image::imageops::rotate270(&img),
        _ => img,
    }
}

/// Decode a JPEG downscaled right away: the decoder computes only 1/2, 1/4 or 1/8 of the pixels
/// (the smallest level that still reaches `max`). For thumbnails from large embedded previews this is many
/// times faster than full decoding and downscaling. Result not yet scaled to `max`.
pub fn jpeg_downscaled(b: &[u8], max: u32) -> Option<RgbImage> {
    use jpeg_decoder::PixelFormat;
    let mut d = jpeg_decoder::Decoder::new(std::io::Cursor::new(b));
    d.read_info().ok()?;
    let m = max.clamp(1, u16::MAX as u32) as u16;
    d.scale(m, m).ok()?;
    let px = d.decode().ok()?;
    let info = d.info()?;
    let (w, h) = (info.width as u32, info.height as u32);
    let rgb = match info.pixel_format {
        PixelFormat::RGB24 => px,
        PixelFormat::L8 => px.iter().flat_map(|&g| [g, g, g]).collect(),
        PixelFormat::L16 => px.chunks_exact(2).flat_map(|g| [g[0], g[0], g[0]]).collect(),
        PixelFormat::CMYK32 => px.chunks_exact(4).flat_map(|c| { let k = 255 - c[3] as u32; [c[0], c[1], c[2]].map(|v| ((255 - v as u32) * k / 255) as u8) }).collect(),
    };
    RgbImage::from_raw(w, h, rgb)
}
