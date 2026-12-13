//! EXIF orientation and quarter turns.

/// Quarter turns (clockwise, to stand upright) of any EXIF orientation; a mirrored one counts as its turn (the
/// development does not mirror). `library::preview::quarter` is the strict form for
/// the library orientation.
pub fn exif_quarters(o: u16) -> u8 {
    match o {
        6 | 5 => 1,
        3 | 4 => 2,
        8 | 7 => 3,
        _ => 0,
    }
}

/// EXIF orientation to quarter turns (0–3).
pub fn exif_orientation(quarter: u8) -> i64 {
    [1, 6, 3, 8][(quarter % 4) as usize]
}
