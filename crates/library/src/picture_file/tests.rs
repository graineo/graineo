use super::*;
use graineo_color::Space;

/// Smooth colours up to the edge of the space, grey and black.
fn samples(w: u32, h: u32) -> Vec<u16> {
    (0..w * h)
        .flat_map(|i| {
            let (x, y) = ((i % w) as f32 / (w - 1) as f32, (i / w) as f32 / (h - 1) as f32);
            [x, y, 0.5 * (1.0 - x) + 0.5 * y * x].map(|v| (v * 65535.0).round() as u16)
        })
        .collect()
}

fn write(path: &Path, w: u32, h: u32, data: &[u16], bits: u8, icc: Option<Vec<u8>>) {
    use image::{codecs, ExtendedColorType, ImageEncoder};
    let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let (bytes, kind): (Vec<u8>, _) = if bits == 16 {
        (data.iter().flat_map(|v| v.to_ne_bytes()).collect(), ExtendedColorType::Rgb16)
    } else {
        (data.iter().map(|v| (v / 257) as u8).collect(), ExtendedColorType::Rgb8)
    };
    fn put(mut e: impl ImageEncoder, icc: Option<Vec<u8>>, bytes: &[u8], w: u32, h: u32, kind: ExtendedColorType) {
        if let Some(icc) = icc {
            e.set_icc_profile(icc).unwrap();
        }
        e.write_image(bytes, w, h, kind).unwrap();
    }
    match path.extension().unwrap().to_str().unwrap() {
        "tif" => put(codecs::tiff::TiffEncoder::new(file), icc, &bytes, w, h, kind),
        "png" => put(codecs::png::PngEncoder::new(file), icc, &bytes, w, h, kind),
        _ => put(codecs::jpeg::JpegEncoder::new_with_quality(file, 98), icc, &bytes, w, h, kind),
    }
}

/// Every kind of file, depth and profile: the values of the space, and those ImageIO reads on the Mac.
#[test]
fn bits_and_profiles_as_the_system_reads_them() {
    let dir = std::env::temp_dir().join(format!("graineo-picture-file-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (w, h) = (96u32, 64u32);
    let data = samples(w, h);
    for (name, bits, most) in [("a.tif", 16u8, 2e-3f32), ("b.png", 16, 2e-3), ("c.tif", 8, 8e-3), ("d.png", 8, 8e-3), ("e.jpg", 8, 6e-2)] {
        for space in [None, Some(Space::Srgb), Some(Space::DisplayP3), Some(Space::AdobeRgb), Some(Space::ProPhotoRgb)] {
            let path = dir.join(name);
            write(&path, w, h, &data, bits, space.map(|s| s.icc().unwrap()));
            let got = open(&path).unwrap().linear().unwrap();
            let same = from_bytes(&std::fs::read(&path).unwrap()).unwrap().linear().unwrap();
            assert!(got == same);
            let s = space.unwrap_or(Space::Srgb);
            let linear: Vec<f32> = data.iter().map(|v| s.decode(if bits == 16 { *v as f32 / 65535.0 } else { (*v / 257) as f32 / 255.0 })).collect();
            let want = graineo_color::convert_linear(&linear, s, Space::Srgb).unwrap();
            // (as the eye sees it: dark values count as much as bright ones)
            let root = |v: f32| v.signum() * v.abs().sqrt();
            let off = |a: &mut dyn Iterator<Item = f32>| got.iter().flatten().zip(a).map(|(a, b)| (root(*a) - root(b)).abs()).sum::<f32>() / want.len() as f32;
            let from_space = off(&mut want.iter().copied());
            #[cfg(target_os = "macos")]
            let from_system = {
                let (sw, sh, px, _) = crate::imageio::linear_full(&path).unwrap();
                assert_eq!((sw, sh), (w as usize, h as usize));
                off(&mut px.into_iter().flatten())
            };
            #[cfg(not(target_os = "macos"))]
            let from_system = 0.0;
            println!("{name} {bits} bits, {:?}: off {from_space:.5} from the space, {from_system:.5} from the system", space.map(|s| s.name()));
            assert!(from_space < most && from_system < most, "{name} {space:?}");
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 16 bits are not cut to 8: a ramp within one 8-bit step keeps its steps.
#[test]
fn sixteen_bits_stay() {
    let path = std::env::temp_dir().join(format!("graineo-sixteen-{}.tif", std::process::id()));
    let data: Vec<u16> = (0..200u16).flat_map(|v| [20000 + v; 3]).collect();
    write(&path, 200, 1, &data, 16, None);
    let got = open(&path).unwrap().linear().unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(got.windows(2).all(|p| p[1][0] > p[0][0]));
}

/// For the screen: a wide colour is brought to sRGB, a picture without a profile stays as it is; what no one can read as a
/// profile counts as none.
#[test]
fn eight_bits_for_the_screen() {
    let img = image::RgbImage::from_pixel(4, 4, image::Rgb([200, 80, 60]));
    let shown = |icc: Option<&[u8]>| Picture { image: DynamicImage::ImageRgb8(img.clone()), colour: colour(icc, true) }.srgb8().unwrap().get_pixel(1, 1).0;
    assert_eq!(shown(None), [200, 80, 60]);
    assert_eq!(shown(Some(b"nonsense")), [200, 80, 60]);
    let wide = shown(Some(&Space::AdobeRgb.icc().unwrap()));
    assert!(wide[0] > 215 && wide[1] < 82, "{wide:?}");
}

#[test]
fn decodes_above_the_default_allocation_limit() {
    // 16-bit RGB PNG of 12000×8000 = 576 MB decoded: above image's 512 MiB default (image::open fails)
    let p = std::env::temp_dir().join(format!("graineo-decode-{}.png", std::process::id()));
    let (w, h) = (12_000u32, 8_000u32);
    image::ImageBuffer::<image::Rgb<u16>, _>::from_pixel(w, h, image::Rgb([1000, 2000, 3000])).save(&p).unwrap();
    assert!(image::open(&p).is_err(), "default limit should refuse it");
    let img = open(&p).unwrap().image;
    std::fs::remove_file(&p).unwrap();
    assert_eq!((img.width(), img.height()), (w, h));
}
