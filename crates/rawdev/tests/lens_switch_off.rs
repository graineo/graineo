//! The switch of the lens corrections: off means no lens correction at all (the key of the detail stage equals the one
//! of a photo with every correction off), not "back to the defaults" (which would be the automatic profile); on again,
//! the stored corrections act as before.

use develop::Settings;
use std::path::PathBuf;

#[test]
fn lens_switch_off_means_no_correction() {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../faces/tests/data/two_faces.png");
    let Some(doc) = rawdev::RawDoc::open(&src, &|| true).ok().flatten() else {
        eprintln!("test picture not readable, skipped");
        return;
    };
    let mut s = Settings::default();
    s.raw.lens_image = Some(true);
    s.raw.lens_manual_distortion = 20.0;
    s.raw.lens_manual_ca_red = -10.0;
    s.defringe_purple_amount = 0.5;
    // nothing corrected at all
    let mut none = Settings::default();
    none.raw.lens = false;
    none.raw.lens_image = Some(false);
    assert_ne!(doc.detail_key(&s), doc.detail_key(&none));
    let mut off = s.clone();
    off.bypass.lens = true;
    assert_eq!(doc.detail_key(&off), doc.detail_key(&none), "off: no profile, no manual sliders");
    let e = doc.effective_settings(&off);
    assert_eq!((e.defringe_purple_amount, e.raw.lens, e.raw.lens_image), (0.0, false, Some(false)));
    // the defaults would mean the automatic profile for a RAW: off is not that
    assert!(Settings::default().raw.lens);
    // on again: as before
    off.bypass.lens = false;
    assert_eq!(doc.detail_key(&off), doc.detail_key(&s));
}
