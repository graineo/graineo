//! Dates in the EXIF form "YYYY:MM:DD HH:MM:SS".

/// Seconds since 1970 (camera time) → "YYYY:MM:DD HH:MM:SS" (H. Hinnant, "civil_from_days").
pub fn exif_date_from_secs(t: i64) -> String {
    let (days, secs) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}:{m:02}:{d:02} {:02}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
}

/// A date as the EXIF form "YYYY:MM:DD HH:MM:SS" (also accepts "YYYY-MM-DDTHH:MM:SS"). None: not a date.
pub fn normalize_date(s: &str) -> Option<String> {
    let s = s.trim();
    let b = s.as_bytes().get(..19)?;
    let ok = b.iter().enumerate().all(|(i, &c)| match i {
        4 | 7 => c == b':' || c == b'-',
        10 => c == b' ' || c == b'T',
        13 | 16 => c == b':',
        _ => c.is_ascii_digit(),
    });
    ok.then(|| format!("{}:{}:{} {}", &s[0..4], &s[5..7], &s[8..10], &s[11..19]))
}
