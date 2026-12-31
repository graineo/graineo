//! Profiled JPEG/TIFF writers. Samples must already be encoded in the declared space.
//! Standard sRGB delegates to the old writers byte for byte.
use super::*;
use graineo_color::Space;
pub fn write_jpeg(img: &Rgb16, path: &Path, quality: u8, space: Space) -> std::io::Result<()> {
    if space==Space::Srgb{return super::write_jpeg(img,path,quality)}
    // JPEG stores dimensions in 16 bits. A cast would truncate a panorama e.g.
    // from 65,537 to 1 pixel; reject before opening the target file.
    let dimension = |n| u16::try_from(n).ok().filter(|&n| n > 0);
    let (Some(width), Some(height)) = (dimension(img.width), dimension(img.height)) else {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "JPEG unterstützt Bildmaße von 1 bis 65.535 Pixeln; für größere Bilder TIFF wählen"));
    };
    let icc = space.icc().map_err(std::io::Error::other)?;
    super::write_jpeg_bytes(img, path, quality, width, height, Some(&icc))
}

/// 16-bit TIFF (sRGB, with embedded ICC profile if available).
pub fn write_tiff16(img: &Rgb16, path: &Path, space: Space) -> std::io::Result<()> {
    if space==Space::Srgb{return super::write_tiff16(img,path)}
    use tiffw::Value::*;
    let mut tags = vec![
        (256, Long(vec![img.width as u32])),
        (257, Long(vec![img.height as u32])),
        (258, Short(vec![16, 16, 16])),
        (259, Short(vec![1])),
        (262, Short(vec![2])),
        (274, Short(vec![1])),
        (277, Short(vec![3])),
        (278, Long(vec![img.height as u32])),
        (284, Short(vec![1])),
        (305, Ascii(SOFTWARE.into())),
    ];
    { let icc=space.icc().map_err(std::io::Error::other)?;
        tags.push((34675, Undefined(icc)));
    }
    let bytes: Vec<u8> = img.data.iter().flat_map(|v| v.to_le_bytes()).collect();
    tiffw::write(std::io::BufWriter::new(sysdirs::vfs::File::create(path)?), tags, &bytes)
}

