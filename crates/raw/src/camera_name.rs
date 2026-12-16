//! The one place that forms the display name of a camera from the EXIF Make and Model.
//!
//! Files write both in their own way ("RICOH IMAGING COMPANY, LTD." + "PENTAX K-1", "NIKON CORPORATION" + "NIKON D850",
//! "SONY" + "ILCE-7M3", the RAW decoder's cleaned "Pentax" + "K-1"). All of them end in the same name: the brand once,
//! in its usual spelling, then the model as the camera writes it ("Pentax K-1", "Nikon D850", "Sony ILCE-7M3").
//!
//! This is a name for the eye and for the filter columns. It is never a key: settings per camera (camera defaults,
//! looks, lens and noise profiles, rules) stay on the raw maker and model text of the file.

/// Known brands: display name and the leading words (upper case) that name it in a maker or model text. The longest
/// match wins.
const BRANDS: &[(&str, &[&str])] = &[
    ("Canon", &["CANON"]),
    ("Nikon", &["NIKON"]),
    ("Sony", &["SONY"]),
    ("Fujifilm", &["FUJIFILM"]),
    ("Fujifilm", &["FUJI"]),
    ("Panasonic", &["PANASONIC"]),
    ("Sigma", &["SIGMA"]),
    ("Leica", &["LEICA"]),
    ("Samsung", &["SAMSUNG"]),
    ("Konica Minolta", &["KONICA", "MINOLTA"]),
    ("Konica Minolta", &["KONICA"]),
    ("Hasselblad", &["HASSELBLAD"]),
    ("Phase One", &["PHASE", "ONE"]),
    ("Apple", &["APPLE"]),
    ("Google", &["GOOGLE"]),
    ("Olympus", &["OLYMPUS"]),
    ("OM System", &["OM", "SYSTEM"]),
    ("OM System", &["OM", "DIGITAL", "SOLUTIONS"]),
    ("Pentax", &["PENTAX"]),
    ("Ricoh", &["RICOH"]),
    ("Kodak", &["KODAK"]),
    ("Kodak", &["EASTMAN", "KODAK"]),
    ("Casio", &["CASIO"]),
    ("Epson", &["EPSON"]),
    ("Sanyo", &["SANYO"]),
    ("Mamiya", &["MAMIYA"]),
    ("Minolta", &["MINOLTA"]),
    ("Xiaomi", &["XIAOMI"]),
    ("Huawei", &["HUAWEI"]),
    ("DJI", &["DJI"]),
    ("GoPro", &["GOPRO"]),
    ("Blackmagic Design", &["BLACKMAGIC"]),
];

/// Words of a company name that do not belong to the brand ("NIKON CORPORATION", "RICOH IMAGING COMPANY, LTD.").
const COMPANY_WORDS: &[&str] = &["CORPORATION", "CORP", "COMPANY", "CO", "LTD", "INC", "IMAGING", "CAMERA", "AG", "GMBH", "ELECTRONICS", "DIGITAL", "SOLUTIONS"];

fn word_key(w: &str) -> String {
    w.trim_matches(|c: char| c == ',' || c == '.' || c == ';').to_uppercase()
}

/// The brand at the start of `text` and how many words it takes.
fn brand_prefix(text: &str) -> Option<(&'static str, usize)> {
    let words: Vec<String> = text.split_whitespace().map(word_key).collect();
    BRANDS.iter().filter(|(_, w)| words.len() >= w.len() && w.iter().zip(&words).all(|(a, b)| a == b)).max_by_key(|(_, w)| w.len()).map(|(name, w)| (*name, w.len()))
}

/// `text` without its first `n` words.
fn skip_words(text: &str, n: usize) -> String {
    text.split_whitespace().skip(n).collect::<Vec<_>>().join(" ")
}

fn first_word_upper(text: &str) -> String {
    text.split_whitespace().next().unwrap_or("").to_uppercase()
}

/// A Pentax model without the brand in front ("K-1", "KP", "K10D", "645Z", "Q-S1").
fn pentax_model(model: &str) -> bool {
    let w = first_word_upper(model);
    let k_number = w.strip_prefix('K').is_some_and(|r| {
        let d = r.trim_end_matches('D');
        d.len() >= 2 && d.chars().all(|c| c.is_ascii_digit())
    });
    w.starts_with("K-") || w == "KP" || w == "KF" || w.starts_with("645") || matches!(w.as_str(), "Q" | "Q7" | "Q10" | "Q-S1") || k_number
}

/// An OM System model ("OM-1", "OM-5 Mark II"); the OM-D line stays Olympus.
fn om_model(model: &str) -> bool {
    first_word_upper(model).strip_prefix("OM-").is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
}

/// The brand a bare model (no maker) belongs to, for the few families whose name says it.
fn brand_of_bare_model(model: &str) -> Option<&'static str> {
    let u = first_word_upper(model);
    if om_model(model) {
        return Some("OM System");
    }
    if pentax_model(model) {
        return Some("Pentax");
    }
    if u == "GR" || u == "GRD" {
        return Some("Ricoh");
    }
    if matches!(u.as_str(), "EOS" | "POWERSHOT" | "IXUS") {
        return Some("Canon");
    }
    if matches!(u.as_str(), "IPHONE" | "IPAD") {
        return Some("Apple");
    }
    if ["ILCE-", "ILCA-", "ILME-", "DSC-", "NEX-", "SLT-", "ZV-", "DSLR-A"].iter().any(|p| u.starts_with(p)) {
        return Some("Sony");
    }
    if u.starts_with("DMC-") || u.starts_with("DC-") {
        return Some("Panasonic");
    }
    None
}

/// An unknown maker as a name: company words dropped, a shouting upper case made a name ("KODAK" → "Kodak").
fn plain_maker(maker: &str) -> String {
    let kept: Vec<&str> = maker.split_whitespace().filter(|w| !COMPANY_WORDS.contains(&word_key(w).as_str())).collect();
    let kept = if kept.is_empty() { maker.split_whitespace().collect() } else { kept };
    kept.iter()
        .map(|w| {
            let w = w.trim_matches(',');
            if w.chars().count() > 3 && w.chars().all(|c| !c.is_lowercase()) {
                let mut c = w.chars();
                c.next().map(|f| f.to_uppercase().chain(c.flat_map(|x| x.to_lowercase())).collect()).unwrap_or_default()
            } else {
                w.to_string()
            }
        })
        .collect::<Vec<String>>()
        .join(" ")
}

fn join(brand: &str, rest: &str) -> String {
    match (brand.is_empty(), rest.is_empty()) {
        (_, true) => brand.to_string(),
        (true, false) => rest.to_string(),
        _ => format!("{brand} {rest}"),
    }
}

/// Camera name for display: the brand once in its usual spelling, then the model as the camera writes it.
/// `("RICOH IMAGING COMPANY, LTD.", "PENTAX K-1")` → "Pentax K-1", `("NIKON CORPORATION", "NIKON D850")` →
/// "Nikon D850", `("SONY", "ILCE-7M3")` → "Sony ILCE-7M3", `("Canon", "EOS R5")` → "Canon EOS R5". The maker may be
/// empty (the model alone is all a library row keeps): the brand is then taken from the model's first word or, for a
/// few families, from the shape of the model ("K-1", "EOS R5", "ILCE-7M3"). Maker and model of the RAW decoder
/// (cleaned) and of the file (raw EXIF text) give the same name.
pub fn camera_display(maker: &str, model: &str) -> String {
    let maker = maker.split_whitespace().collect::<Vec<_>>().join(" ");
    let model = model.split_whitespace().collect::<Vec<_>>().join(" ");
    // the model names its brand: "PENTAX K-1", "NIKON D850", "RICOH GR III"
    if let Some((brand, n)) = brand_prefix(&model) {
        let rest = skip_words(&model, n);
        let brand = if brand == "Olympus" && om_model(&rest) { "OM System" } else { brand };
        return join(brand, &rest);
    }
    if let Some((brand, _)) = brand_prefix(&maker) {
        // one company, two brands: decided by the model
        let brand = match brand {
            "Ricoh" | "Pentax" if pentax_model(&model) => "Pentax",
            "Olympus" | "OM System" if om_model(&model) => "OM System",
            "OM System" => "Olympus",
            b => b,
        };
        return join(brand, &model);
    }
    if maker.is_empty() {
        return join(brand_of_bare_model(&model).unwrap_or(""), &model);
    }
    // an unknown maker: its first word may start the model as well ("KODAK EASYSHARE")
    let first = maker.split_whitespace().next().map(word_key).unwrap_or_default();
    let rest = if model.split_whitespace().next().is_some_and(|w| word_key(w) == first) { skip_words(&model, 1) } else { model };
    join(&plain_maker(&maker), &rest)
}

/// [`camera_display`] for a name that is all a library row keeps (the model as the file wrote it, no maker).
pub fn camera_label(camera: &str) -> String {
    camera_display("", camera)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_name_table() {
        let cases = [
            ("RICOH IMAGING COMPANY, LTD.", "PENTAX K-1", "Pentax K-1"),
            ("RICOH IMAGING COMPANY, LTD.", "RICOH GR III", "Ricoh GR III"),
            ("RICOH IMAGING COMPANY, LTD.", "GR III", "Ricoh GR III"),
            ("RICOH IMAGING COMPANY, LTD.", "K-3 Mark III", "Pentax K-3 Mark III"),
            ("PENTAX Corporation", "PENTAX K10D", "Pentax K10D"),
            ("Pentax", "K-1", "Pentax K-1"),
            ("NIKON CORPORATION", "NIKON D850", "Nikon D850"),
            ("NIKON CORPORATION", "NIKON Z 6_2", "Nikon Z 6_2"),
            ("NIKON CORPORATION", "COOLPIX P1000", "Nikon COOLPIX P1000"),
            ("OLYMPUS IMAGING CORP.", "E-M5", "Olympus E-M5"),
            ("OLYMPUS CORPORATION", "E-M1MarkII", "Olympus E-M1MarkII"),
            ("OLYMPUS IMAGING CORP.", "OLYMPUS E-PL7", "Olympus E-PL7"),
            ("OM Digital Solutions", "OM-1", "OM System OM-1"),
            ("OM Digital Solutions", "E-M1MarkIII", "Olympus E-M1MarkIII"),
            ("OM Digital Solutions", "TG-6", "Olympus TG-6"),
            ("OM Digital Solutions", "OM-5", "OM System OM-5"),
            ("SONY", "ILCE-7M3", "Sony ILCE-7M3"),
            ("Canon", "Canon EOS R5", "Canon EOS R5"),
            ("Canon", "EOS R5", "Canon EOS R5"),
            ("FUJIFILM", "X-T2", "Fujifilm X-T2"),
            ("Panasonic", "DC-S5", "Panasonic DC-S5"),
            ("SIGMA", "SIGMA sd Quattro", "Sigma sd Quattro"),
            ("SIGMA", "DP3 Merrill", "Sigma DP3 Merrill"),
            ("SIGMA", "SIGMA fp L", "Sigma fp L"),
            ("Sigma", "Sigma BF", "Sigma BF"),
            ("LEICA CAMERA AG", "LEICA Q2", "Leica Q2"),
            ("Leica Camera AG", "Q2", "Leica Q2"),
            ("SAMSUNG", "NX1", "Samsung NX1"),
            ("KONICA MINOLTA", "DYNAX 5D", "Konica Minolta DYNAX 5D"),
            ("Hasselblad", "L2D-20c", "Hasselblad L2D-20c"),
            ("Phase One", "IQ4 150MP", "Phase One IQ4 150MP"),
            ("Apple", "iPhone 14", "Apple iPhone 14"),
            ("Google", "Pixel 7", "Google Pixel 7"),
            ("EASTMAN KODAK COMPANY", "KODAK EASYSHARE Z981", "Kodak EASYSHARE Z981"),
            ("Acme Imaging Co., Ltd.", "X1", "Acme X1"),
            ("", "PENTAX K-1", "Pentax K-1"),
            ("", "NIKON D850", "Nikon D850"),
            ("", "ILCE-7M3", "Sony ILCE-7M3"),
            ("", "EOS RP", "Canon EOS RP"),
            ("", "K-1", "Pentax K-1"),
            ("", "Something 1", "Something 1"),
            ("SIGMA", "", "Sigma"),
            ("", "", ""),
        ];
        for (maker, model, want) in cases {
            assert_eq!(camera_display(maker, model), want, "{maker:?} + {model:?}");
        }
    }

    #[test]
    fn decoder_and_file_agree() {
        // RAW decoder (cleaned make and model) and the raw EXIF text of a JPEG of the same camera
        assert_eq!(camera_display("Pentax", "K-1"), camera_display("RICOH IMAGING COMPANY, LTD.", "PENTAX K-1"));
        assert_eq!(camera_display("Nikon", "D850"), camera_display("NIKON CORPORATION", "NIKON D850"));
        assert_eq!(camera_display("Sony", "ILCE-7M3"), camera_display("SONY", "ILCE-7M3"));
        assert_eq!(camera_display("Olympus", "E-M5"), camera_display("OLYMPUS IMAGING CORP.", "E-M5"));
    }

    #[test]
    fn the_name_is_stable() {
        for (m, n) in [("RICOH IMAGING COMPANY, LTD.", "PENTAX K-1"), ("SONY", "ILCE-7M3"), ("", "EOS RP"), ("Acme Co.", "X1")] {
            let once = camera_display(m, n);
            assert_eq!(camera_label(&once), once);
        }
    }

    #[test]
    fn label_of_a_library_name() {
        assert_eq!(camera_label("PENTAX K-1"), "Pentax K-1");
        assert_eq!(camera_label("Pentax K-1"), "Pentax K-1");
        assert_eq!(camera_label("DP2 Merrill"), "DP2 Merrill");
    }
}
