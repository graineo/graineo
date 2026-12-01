//! Presence (clarity, vibrance, saturation, texture) has a switch of its own since 1.7. An edit stored before, with the
//! basic settings switched off, must give the same picture as then: presence counts as switched off with them.

use develop::Settings;
use std::path::PathBuf;

#[test]
fn old_edit_with_basic_off_keeps_its_picture() {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../faces/tests/data/two_faces.png");
    let Some(doc) = rawdev::RawDoc::open(&src, &|| true).ok().flatten() else {
        eprintln!("test picture not readable, skipped");
        return;
    };
    // as stored before 1.7: `bypass` without `presence`
    let old = r#"{"exposure":0.4,"clarity":0.6,"vibrance":0.5,"saturation":-0.3,"raw":{"texture":0.4},"bypass":{"basic":true}}"#;
    let s: Settings = serde_json::from_str(old).unwrap();
    assert!(s.bypass.presence, "presence follows the switched-off basic settings");
    // the picture as before 1.7: basic and presence both at their defaults
    let mut before = s.clone();
    before.exposure = 0.0;
    let d = Settings::default();
    (before.clarity, before.vibrance, before.saturation, before.raw.texture) = (d.clarity, d.vibrance, d.saturation, d.raw.texture);
    before.bypass = Default::default();
    assert_eq!(doc.render_preview(&s).data, doc.render_preview(&before).data, "old edit changed its picture");
    // the test sees the difference: with presence on, the same edit looks different
    let mut wrong = s.clone();
    wrong.bypass.presence = false;
    assert_ne!(doc.render_preview(&wrong).data, doc.render_preview(&before).data);
    // basic on: presence keeps its own switch (on)
    let on: Settings = serde_json::from_str(r#"{"clarity":0.6,"bypass":{"basic":false}}"#).unwrap();
    assert!(!on.bypass.presence);
    // stored since 1.7: the own switch wins
    let new: Settings = serde_json::from_str(r#"{"clarity":0.6,"bypass":{"basic":true,"presence":false}}"#).unwrap();
    assert!(!new.bypass.presence);
    let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(back.bypass, s.bypass);
}
