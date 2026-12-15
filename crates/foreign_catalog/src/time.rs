//! Capture times without a date/time dependency.

/// A capture time as wall-clock reading of the camera.
///
/// `local_seconds` counts seconds since 1970-01-01 00:00 *of the wall clock* (the local time written as if it were
/// UTC). `offset_minutes` is the zone of that wall clock when the source records one (DxO `ShotDate`, XMP with zone);
/// Capture One stores the camera clock as UTC without zone, so it is `None` there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CaptureTime {
    pub local_seconds: i64,
    pub offset_minutes: Option<i16>,
}

impl CaptureTime {
    /// Civil fields `(year, month, day, hour, minute, second)` of the wall clock.
    pub fn civil(&self) -> (i64, u32, u32, u32, u32, u32) {
        let days = self.local_seconds.div_euclid(86_400);
        let secs = self.local_seconds.rem_euclid(86_400);
        let (y, m, d) = civil_from_days(days);
        (y, m, d, (secs / 3600) as u32, (secs / 60 % 60) as u32, (secs % 60) as u32)
    }

    /// Parses ISO 8601 (`2026-03-14T09:20:07`, optional fraction, `Z` or `±hh:mm`) and the EXIF form
    /// (`2026:03:14 09:20:07`). A date alone counts as midnight. `None` for anything else.
    pub fn parse(text: &str) -> Option<CaptureTime> {
        let t = text.trim();
        let b = t.as_bytes();
        if b.len() < 10 || !(b[4] == b'-' || b[4] == b':') || b[7] != b[4] {
            return None;
        }
        let num = |s: &str| -> Option<i64> { (!s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())).then(|| s.parse().ok()).flatten() };
        let year = num(t.get(0..4)?)?;
        let month = num(t.get(5..7)?)?;
        let day = num(t.get(8..10)?)?;
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return None;
        }
        let mut rest = &t[10..];
        let (mut h, mut mi, mut s) = (0, 0, 0);
        let mut offset = None;
        if let Some(r) = rest.strip_prefix(['T', ' ']) {
            h = num(r.get(0..2)?)?;
            if r.as_bytes().get(2) != Some(&b':') {
                return None;
            }
            mi = num(r.get(3..5)?)?;
            rest = &r[5..];
            if let Some(r2) = rest.strip_prefix(':') {
                s = num(r2.get(0..2)?)?;
                rest = &r2[2..];
            }
            if let Some(r2) = rest.strip_prefix(['.', ',']) {
                let n = r2.bytes().take_while(u8::is_ascii_digit).count();
                rest = &r2[n..];
            }
            if h > 23 || mi > 59 || s > 60 {
                return None;
            }
        }
        if rest == "Z" || rest == "z" {
            offset = Some(0);
        } else if let Some(sign) = rest.chars().next().filter(|c| *c == '+' || *c == '-') {
            let r = &rest[1..];
            let (oh, om) = match r.len() {
                5 if r.as_bytes()[2] == b':' => (num(r.get(0..2)?)?, num(r.get(3..5)?)?),
                4 => (num(r.get(0..2)?)?, num(r.get(2..4)?)?),
                2 => (num(r)?, 0),
                _ => return None,
            };
            if oh > 23 || om > 59 {
                return None;
            }
            let m = (oh * 60 + om) as i16;
            offset = Some(if sign == '-' { -m } else { m });
        } else if !rest.is_empty() {
            return None;
        }
        let days = days_from_civil(year, month as u32, day as u32);
        Some(CaptureTime { local_seconds: days * 86_400 + h * 3600 + mi * 60 + s, offset_minutes: offset })
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (H. Hinnant's algorithm).
pub(crate) fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { yoe + era * 400 + 1 } else { yoe + era * 400 }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso_and_exif() {
        let t = CaptureTime::parse("2026-03-14T09:20:07.1234567Z").unwrap();
        assert_eq!(t.civil(), (2026, 3, 14, 9, 20, 7));
        assert_eq!(t.offset_minutes, Some(0));
        let t = CaptureTime::parse("2026:03:14 09:20:07").unwrap();
        assert_eq!(t.offset_minutes, None);
        assert_eq!(CaptureTime::parse("2026-03-14T09:20:07+02:00").unwrap().offset_minutes, Some(120));
        assert_eq!(CaptureTime::parse("2026-03-14T09:20:07-0530").unwrap().offset_minutes, Some(-330));
        assert_eq!(CaptureTime::parse("2026-03-14").unwrap().civil().3, 0);
        for bad in ["", "2026", "2026-13-01", "2026-03-14T25:00", "2026-03-14Tab:cd", "2026-03-14 09:20:07 junk", "ä026-03-14"] {
            assert_eq!(CaptureTime::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn civil_roundtrip() {
        for days in [-719_162, -1, 0, 1, 20_000, 2_932_896] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
    }
}
