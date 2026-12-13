//! Plain parts of the Lightroom data graineo takes over: the as-shot reference line of a develop settings text and
//! Lightroom's orientation codes.

/// Name of the line graineo appends to a taken-over settings text when the catalog knows Lightroom's own as-shot
/// white balance of the photo: `graineoAsShot = { Temperature = 8000, Tint = 1 }`. It stands after the settings
/// table (which stays unchanged character for character), so every reader of the table ignores it;
/// `rawdev::lightroom::from_catalog` reads it as the key of the same name.
///
/// Why: Lightroom's temperature/tint are absolute numbers computed with its own camera profile. Where its matrices
/// differ from the ones graineo uses, the same numbers mean another colour. Read as a distance from Lightroom's
/// as-shot value they carry over independently of the camera (`rawdev::wb::from_lightroom_relative`).
pub const AS_SHOT_KEY: &str = "graineoAsShot";

/// `text` with the as-shot reference line (see [`AS_SHOT_KEY`]); a line already there is replaced.
pub fn with_as_shot(text: &str, kelvin: f64, tint: f64) -> String {
    format!("{}\n{AS_SHOT_KEY} = {{ Temperature = {kelvin}, Tint = {tint} }}", without_as_shot(text).trim_end())
}

/// `text` without the as-shot reference line.
pub fn without_as_shot(text: &str) -> &str {
    match text.find(&format!("\n{AS_SHOT_KEY} = ")) {
        Some(i) => &text[..i],
        None => text,
    }
}

/// EXIF orientation from Lightroom's text (`AB` = normal, `BC` = 90° right, `CD` = 180°,
/// `DA` = 90° left; mirrored: `BA`, `CB`, `DC`, `AD`).
pub fn orientation_from_lightroom(o: &str) -> Option<i64> {
    Some(match o {
        "AB" => 1,
        "BA" => 2,
        "CD" => 3,
        "DC" => 4,
        "CB" => 5,
        "BC" => 6,
        "AD" => 7,
        "DA" => 8,
        _ => return None,
    })
}
