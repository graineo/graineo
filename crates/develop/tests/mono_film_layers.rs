//! A black-and-white film on a Merrill photo in the black-and-white treatment: exposed from the sensor layers it gives
//! the picture of the colour treatment (the way of the film recipes), on the processor and on the graphics card.
//! Edits stored before the marker existed keep their picture.
//!
//! Runs only when `GRAINEO_TEST_MERRILL_PHOTOS` lists Merrill X3F files (separated by `:`).

use develop::{Settings, SppEngine};

fn film(monochrome: bool, from_layers: bool) -> Settings {
    let mut s = Settings { monochrome, mono_film_from_layers: from_layers, ..Default::default() };
    s.film.active = true;
    s.film.stock = "kodak_trix_400".into();
    s
}

#[test]
fn the_treatment_does_not_change_a_film_exposed_from_the_layers() {
    let Some(list) = std::env::var_os("GRAINEO_TEST_MERRILL_PHOTOS") else {
        eprintln!("GRAINEO_TEST_MERRILL_PHOTOS not set, skipped");
        return;
    };
    for path in std::env::split_paths(&list) {
        for engine in [SppEngine::Reference, SppEngine::Fast] {
            let render = |s: &Settings| develop::spp::render_full(&path, s, engine).expect("render").0;
            let colour = render(&film(false, false));
            let mono = render(&film(true, true));
            assert!(colour.data == mono.data, "{} {engine:?}: the same film, the same picture", path.display());
            let stored = render(&film(true, false));
            assert!(stored.data != mono.data, "{} {engine:?}: the grey value is not the film's exposure", path.display());
            let mean = |d: &[u16]| d.iter().map(|&v| v as f64).sum::<f64>() / d.len() as f64;
            eprintln!("{} {engine:?}: colour = black and white, mean {:.0}; stored edit {:.0}", path.display(), mean(&mono.data), mean(&stored.data));
        }
    }
}

#[test]
fn the_base_is_the_colour_one_only_for_a_film_from_the_layers() {
    if develop::film::stock("kodak_trix_400").is_none() {
        return; // no film data
    }
    let stored = film(true, false);
    assert!(stored.spp_key_class(false).mono, "stored edits keep the grey base");
    assert!(!serde_json::to_string(&stored).unwrap().contains("monoFilmFromLayers"), "and their stored form");
    let new = film(true, true);
    assert_eq!(new.spp_key_class(false), film(false, false).spp_key_class(false));
    assert_eq!(new.spp_key_class(true), stored.spp_key_class(true), "other cameras: unchanged");
    let mut colour_film = new.clone();
    colour_film.film.stock = "kodak_portra_400".into();
    assert!(colour_film.spp_key_class(false).mono, "a colour film in black and white stays on the grey base");
    let mut off = new.clone();
    off.film.layer_exposure = false;
    assert!(off.spp_key_class(false).mono);
}
