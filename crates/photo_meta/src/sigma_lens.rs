//! The lens of a Sigma X3F as the file names it: PROP list (SD9 ... SD1 Merrill, DP Merrill) or the EXIF of the embedded
//! JPEG (sd Quattro). Shared by the development (lens profiles) and the library's index (lens column, filter).

use std::path::Path;

/// Read the PROP list without loading the whole file (header, directory, PROP: a few KB).
pub fn read_props(path: &Path) -> Option<x3f::PropList> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = sysdirs::vfs::File::open(path).ok()?;
    let size = f.metadata().ok()?.len();
    let mut read_at = |off: u64, len: usize| -> Option<Vec<u8>> {
        if off.checked_add(len as u64)? > size || len > 4 << 20 {
            return None;
        }
        f.seek(SeekFrom::Start(off)).ok()?;
        let mut b = vec![0u8; len];
        f.read_exact(&mut b).ok()?;
        Some(b)
    };
    let le32 = |d: &[u8], o: usize| -> Option<u32> { Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?)) };
    if read_at(0, 4)? != b"FOVb" {
        return None;
    }
    let dir = u64::from(le32(&read_at(size.checked_sub(4)?, 4)?, 0)?);
    let head = read_at(dir, 12)?;
    if &head[0..4] != b"SECd" {
        return None;
    }
    let count = (le32(&head, 8)? as usize).min(1000);
    let table = read_at(dir + 12, count * 12)?;
    let i = (0..count).find(|i| &table[i * 12 + 8..i * 12 + 12] == b"PROP")?;
    let (off, len) = (le32(&table, i * 12)?, le32(&table, i * 12 + 4)?);
    x3f::PropList::parse(&read_at(off.into(), len as usize)?).ok()
}

/// Lens of a Sigma shot as the lens profiles see it.
#[derive(Clone, Debug, PartialEq)]
pub struct FoveonLens {
    /// camera model as the file names it ("SIGMA SD1 Merrill", "SIGMA sd Quattro")
    pub model: String,
    /// name of an interchangeable lens; `None` for the compact cameras (fixed lens) and lenses without data
    pub lens: Option<String>,
    pub focal: Option<f32>,
    pub aperture: Option<f32>,
}

/// Sigma's lens IDs (PROP `LENSMODEL` / MakerNote LensType of the SD cameras) with a known name. The IDs of the SA-mount
/// "Global Vision" lenses as written by the SD1 Merrill (8010 confirmed by a sample file with focal range 24–105 and
/// aperture range 4–22, 8015 by files with 24 mm and aperture range 1.4–16 – the only Sigma 24/1.4 with SA mount;
/// 8005 and 8009 as listed in ExifTool's Sigma lens table). Other IDs are named from the focal
/// and aperture range in the file ([`lens_from_props`]), which the fuzzy lensfun matching resolves just as well.
const SD_LENS_IDS: &[(&str, &str)] = &[("8005", "SIGMA 35mm F1.4 DG HSM | A"), ("8009", "SIGMA 18-35mm F1.8 DC HSM | A"), ("8010", "SIGMA 24-105mm F4 DG OS HSM | A"), ("8015", "SIGMA 24mm F1.4 DG HSM | A")];

/// Camera with an interchangeable lens (SD9 … SD1 Merrill, sd Quattro (H)); the DP compacts have a fixed lens.
pub fn interchangeable(model: &str) -> bool {
    model.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w.len() >= 2 && w[..2].eq_ignore_ascii_case("sd"))
}

/// Name of a Sigma lens ID (PROP `LENSMODEL`, makernote LensType) from [`SD_LENS_IDS`]; `None` for the others.
pub fn lens_of_id(id: &str) -> Option<String> {
    let id = id.trim();
    SD_LENS_IDS.iter().find(|(k, _)| k.eq_ignore_ascii_case(id)).map(|(_, n)| n.to_string())
}

/// Lens name from the PROP list of a Merrill/Classic SD camera: a known lens ID, else "SIGMA 50-100mm F1.8" from the
/// focal and aperture range (`None` without a range).
pub fn lens_from_props(props: &x3f::PropList) -> Option<String> {
    if let Some(n) = props.get("LENSMODEL").and_then(lens_of_id) {
        return Some(n);
    }
    let nums = |k: &str| -> Vec<f32> { props.get(k).map(|v| v.split(|c: char| !(c.is_ascii_digit() || c == '.')).filter_map(|t| t.parse().ok()).collect()).unwrap_or_default() };
    let (f, a) = (nums("LENSFRANGE"), nums("LENSARANGE"));
    // the ranges come in either order ("50 to 150", "22 to 2.8" on the SD14): the shortest focal length and the
    // largest aperture name the lens
    let least = |v: &[f32]| v.iter().copied().filter(|x| *x > 0.0).reduce(f32::min);
    let (f0, a0) = (least(&f)?, least(&a)?);
    let f1 = f.iter().copied().fold(f0, f32::max);
    let focal = if f1 > f0 { format!("{f0}-{f1}mm") } else { format!("{f0}mm") };
    Some(format!("SIGMA {focal} F{a0}"))
}

/// [`read_foveon_lens_with`] without EXIF already at hand.
pub fn read_foveon_lens(path: &Path) -> Option<FoveonLens> {
    read_foveon_lens_with(path, None)
}

/// Camera, lens, focal length and aperture of a Sigma X3F, uncached: from the PROP list (Merrill, Classic) or from the
/// EXIF of the embedded JPEG (sd Quattro: EXIF LensModel); `exif` is that EXIF when the caller has read it already.
/// The one place that names the lens of a Sigma file: the development (`develop::lens::foveon_lens`) and the library's
/// index (`library::exif`) both ask here.
pub fn read_foveon_lens_with(path: &Path, exif: Option<&x3f::exif::JpegExif>) -> Option<FoveonLens> {
    if let Some(p) = read_props(path) {
        let model = p.get("CAMMODEL").map(|m| m.trim().to_string()).filter(|m| !m.is_empty())?;
        let num = |k: &str| p.get(k).and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite() && *v > 0.0);
        let lens = interchangeable(&model).then(|| lens_from_props(&p)).flatten();
        return Some(FoveonLens { model, lens, focal: num("FLENGTH"), aperture: num("APERTURE") });
    }
    let own;
    let e = match exif {
        Some(e) => e,
        None => {
            own = [true, false].into_iter().find_map(|large| x3f::exif::parse_jpeg_exif(&x3f::read_embedded_jpeg_up_to(path, large, 128 * 1024).ok()?))?;
            &own
        }
    };
    let model = e.model.as_deref().map(str::trim).filter(|m| !m.is_empty())?;
    let model = if model.to_ascii_uppercase().starts_with("SIGMA") { model.to_string() } else { format!("SIGMA {model}") };
    let lens = e.lens_model.as_deref().map(str::trim).filter(|l| !l.is_empty() && interchangeable(&model)).map(str::to_string);
    Some(FoveonLens { model, lens, focal: e.focal_length.map(|v| v as f32), aperture: e.f_number.map(|v| v as f32) })
}

#[cfg(any(test, feature = "test-support"))]
pub mod tests {
    use super::*;

    /// A minimal X3F: header, one PROP section, directory (what `read_props` reads), no image data.
    pub fn x3f_with_props(pairs: &[(&str, &str)]) -> Vec<u8> {
        let mut chars: Vec<u16> = Vec::new();
        let mut table = Vec::new();
        for (k, v) in pairs {
            let (ko, vo) = (chars.len() as u32, (chars.len() + k.len() + 1) as u32);
            chars.extend(k.encode_utf16().chain([0]));
            chars.extend(v.encode_utf16().chain([0]));
            table.push((ko, vo));
        }
        let mut prop = b"SECp".to_vec();
        prop.extend_from_slice(&[0; 4]);
        prop.extend_from_slice(&(pairs.len() as u32).to_le_bytes());
        prop.extend_from_slice(&[0; 12]);
        for (ko, vo) in table {
            prop.extend_from_slice(&ko.to_le_bytes());
            prop.extend_from_slice(&vo.to_le_bytes());
        }
        for c in chars {
            prop.extend_from_slice(&c.to_le_bytes());
        }
        let mut f = b"FOVb".to_vec();
        f.resize(64, 0);
        let prop_at = f.len() as u32;
        f.extend_from_slice(&prop);
        let dir_at = f.len() as u32;
        f.extend_from_slice(b"SECd");
        f.extend_from_slice(&[0; 4]);
        f.extend_from_slice(&1u32.to_le_bytes());
        f.extend_from_slice(&prop_at.to_le_bytes());
        f.extend_from_slice(&(prop.len() as u32).to_le_bytes());
        f.extend_from_slice(b"PROP");
        f.extend_from_slice(&dir_at.to_le_bytes());
        f
    }

    fn lens_of(name: &str, pairs: &[(&str, &str)]) -> Option<FoveonLens> {
        let p = std::env::temp_dir().join(format!("graineo-lens-test-{}-{name}.x3f", std::process::id()));
        std::fs::write(&p, x3f_with_props(pairs)).unwrap();
        let r = read_foveon_lens(&p);
        let _ = std::fs::remove_file(&p);
        r
    }

    /// SD1 Merrill: the lens is named from the PROP list (ID, else ranges); a DP camera has a fixed lens (no name here,
    /// the table of fixed lenses names it).
    #[test]
    fn sd_camera_names_its_lens_dp_does_not() {
        let sd = lens_of("sd1", &[("CAMMODEL", "SIGMA SD1 Merrill"), ("LENSMODEL", "8010"), ("LENSFRANGE", "24 to 105"), ("LENSARANGE", "4 to 22"), ("FLENGTH", "50")]).unwrap();
        assert_eq!(sd.model, "SIGMA SD1 Merrill");
        assert_eq!(sd.lens.as_deref(), Some("SIGMA 24-105mm F4 DG OS HSM | A"));
        assert_eq!(sd.focal, Some(50.0));
        let ranges = lens_of("sd1r", &[("CAMMODEL", "SIGMA SD1"), ("LENSFRANGE", "105"), ("LENSARANGE", "2.8 to 22")]).unwrap();
        assert_eq!(ranges.lens.as_deref(), Some("SIGMA 105mm F2.8"));
        let dp = lens_of("dp2", &[("CAMMODEL", "SIGMA DP2 Merrill"), ("LENSFRANGE", "30"), ("LENSARANGE", "2.8 to 16")]).unwrap();
        assert_eq!(dp.lens, None);
    }

    /// The SD14 writes its aperture range from the smallest to the largest opening ("22 to 2.8"): the lens is named
    /// by its largest aperture and shortest focal length, whatever the order.
    #[test]
    fn ranges_in_either_order() {
        let sd14 = lens_of("sd14", &[("CAMMODEL", "SIGMA SD14"), ("LENSFRANGE", "50 to 150"), ("LENSARANGE", "22 to 2.8")]).unwrap();
        assert_eq!(sd14.lens.as_deref(), Some("SIGMA 50-150mm F2.8"));
        let back = lens_of("sd14b", &[("CAMMODEL", "SIGMA SD14"), ("LENSFRANGE", "150 to 50"), ("LENSARANGE", "2.8 to 22")]).unwrap();
        assert_eq!(back.lens.as_deref(), Some("SIGMA 50-150mm F2.8"));
        assert_eq!(lens_of_id(" 8009 ").as_deref(), Some("SIGMA 18-35mm F1.8 DC HSM | A"));
        assert_eq!(lens_of_id("1234"), None);
    }
}
