//! `meta_audit <list file>`: one JSON line per photo with what each of our header readers returns (measuring tool for
//! the comparison with ExifTool). Reads only. Run with `GRAINEO_DATA_DIR` set to a scratch folder.

use serde_json::{json, Value};
use std::path::Path;

fn props(p: &library::imageio_common::Properties) -> Value {
    json!({"width": p.width, "height": p.height, "orientation": p.orientation, "capture": p.capture, "camera": p.camera, "maker": p.maker, "lens": p.lens, "aperture": p.aperture, "focal": p.focal, "iso": p.iso, "time": p.time})
}

fn one(path: &Path) -> Value {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let format = library::format_from_extension(name).unwrap_or("");
    let x3f = format == "X3F" || format == "X3I";
    let mac = library::exif::read(path, format);
    let port = library::exif::read_header(path, format);
    let own = if x3f { None } else { library::exif_header::read(path) };
    #[cfg(target_os = "macos")]
    let (io, io_gps) = if x3f { (None, None) } else { (library::imageio::properties(path), library::imageio::gps_position(path)) };
    #[cfg(not(target_os = "macos"))]
    let (io, io_gps): (Option<library::imageio_common::Properties>, Option<(f64, f64)>) = (None, None);
    let packet = if x3f { None } else { library::meta_source::embedded_packet(path) };
    let meta = library::meta_read::read(path);
    json!({
        "file": path.to_string_lossy(),
        "format": format,
        "mac": mac,
        "port": port,
        "imageio": io.as_ref().map(props),
        "imageio_gps": io_gps,
        "own": own.as_ref().map(|h| json!({
            "props": props(&h.props), "gps": h.gps, "bias": h.exposure_bias, "focal35": h.focal_length_35mm, "lens_make": h.lens_make,
            "pentax": h.pentax_lens_id, "maker_lens": h.maker_lens, "xmp_lens": h.xmp_lens(), "rating": h.rating, "xp_keywords": h.xp_keywords.len(), "title": h.texts.title.is_some(), "serial": h.texts.body_serial.is_some(), "program": h.exposure_program, "has_xmp": h.xmp.as_ref().map(Vec::len), "has_iptc": h.iptc.as_ref().map(Vec::len),
            "description": h.texts.description, "artist": h.texts.artist, "copyright": h.texts.copyright, "software": h.texts.software,
            "body_serial": h.texts.body_serial, "lens_serial": h.texts.lens_serial, "metering": h.texts.metering, "flash": h.texts.flash, "wb": h.texts.white_balance,
        })),
        "packet": packet.as_ref().and_then(|p| p.values.as_ref()).map(|v| json!({
            "stars": v.stars, "flag": v.flag, "label": v.label, "label_text": v.label_text, "keywords": v.keywords,
            "has_stars": v.has_stars, "has_label": v.has_label, "has_keywords": v.has_keywords,
        })),
        "packet_texts": packet.as_ref().map(|p| p.texts.iter().map(|(k, v)| (format!("{k:?}"), v.clone())).collect::<Vec<_>>()),
        "meta": {
            "texts": meta.texts.iter().map(|(k, v)| (format!("{k:?}"), v.clone())).collect::<Vec<_>>(),
            "gps": meta.gps, "focal35": meta.focal35, "program": meta.program, "metering": meta.metering, "flash": meta.flash, "wb": meta.white_balance,
        },
    })
}

/// What the RAW decoder says about the lens (second mode `--rawler`).
fn rawler_line(path: &Path) -> Value {
    let src = match rawler::rawsource::RawSource::new(path) {
        Ok(s) => s,
        Err(e) => return json!({"file": path.to_string_lossy(), "error": format!("source: {e}")}),
    };
    let dec = match rawler::get_decoder(&src) {
        Ok(d) => d,
        Err(e) => return json!({"file": path.to_string_lossy(), "error": format!("decoder: {e}")}),
    };
    match dec.raw_metadata(&src, &rawler::decoders::RawDecodeParams::default()) {
        Ok(m) => json!({"file": path.to_string_lossy(), "make": m.make, "model": m.model, "exif_lens_model": m.exif.lens_model, "exif_lens_make": m.exif.lens_make,
            "lens_spec": m.exif.lens_spec.map(|v| v.iter().map(|r| format!("{}/{}", r.n, r.d)).collect::<Vec<_>>()),
            "db_lens": m.lens.as_ref().map(|l| l.lens_name.clone()), "db_name": m.lens.as_ref().and_then(raw::lens_db_name),
            "iso": m.exif.iso_speed_ratings, "dto": m.exif.date_time_original, "create": m.exif.create_date, "fnumber": m.exif.fnumber.map(|r| format!("{}/{}", r.n, r.d))}),
        Err(e) => json!({"file": path.to_string_lossy(), "error": format!("metadata: {e}")}),
    }
}

fn main() {
    let mut list = std::env::args().nth(1).expect("list file");
    if list == "--rawler" {
        list = std::env::args().nth(2).expect("list file");
        for line in std::fs::read_to_string(list).expect("readable list").lines().filter(|l| !l.is_empty()) {
            let p = Path::new(line);
            let v = std::panic::catch_unwind(|| rawler_line(p)).unwrap_or_else(|_| json!({"file": line, "panic": true}));
            println!("{v}");
        }
        return;
    }
    for line in std::fs::read_to_string(list).expect("readable list").lines().filter(|l| !l.is_empty()) {
        let p = Path::new(line);
        let v = std::panic::catch_unwind(|| one(p)).unwrap_or_else(|_| json!({"file": line, "panic": true}));
        println!("{v}");
    }
}
