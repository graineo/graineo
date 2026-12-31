//! What a file says about its capture time beyond the second: the fraction of the second and the time zone.
//!
//! The capture time itself stays the local time of the camera to the second ("YYYY-MM-DDThh:mm:ss"): days, filters
//! and groups follow it. A [`CaptureDetail`] always belongs to exactly one such time; whoever holds the pair keeps
//! them together ([`resolve`] only takes values that describe the same second).

/// Fraction of the second and time zone of a capture time, as far as the file names them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CaptureDetail {
    /// fraction of the second in nanoseconds (0 … 999 999 999)
    pub nanos: Option<u32>,
    /// time zone of the local time in minutes east of UTC
    pub utc_offset: Option<i16>,
}

/// One of the three EXIF date tags with its companions (DateTimeOriginal, DateTimeDigitized, DateTime).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stamp {
    /// 'YYYY-MM-DDThh:mm:ss'
    pub time: Option<String>,
    pub detail: CaptureDetail,
}

impl CaptureDetail {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Fields of `self`, missing ones from `other`.
    pub fn or(self, other: Self) -> Self {
        Self { nanos: self.nanos.or(other.nanos), utc_offset: self.utc_offset.or(other.utc_offset) }
    }

    /// Without the time zone: what is left once the clock time was corrected.
    pub fn fraction_only(self) -> Self {
        Self { utc_offset: None, ..self }
    }

    /// From the texts of an EXIF SubSecTime and an OffsetTime tag; what is blank or broken counts as missing.
    pub fn from_exif(sub_sec: Option<&str>, offset: Option<&str>) -> Self {
        Self { nanos: sub_sec.and_then(parse_fraction), utc_offset: offset.and_then(parse_offset) }
    }

    /// From what follows the seconds of an ISO 8601 time (".37+02:00", "Z", "").
    pub fn from_iso_tail(tail: &str) -> Self {
        let (fraction, zone) = match tail.strip_prefix(['.', ',']) {
            Some(t) => t.split_at(t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len())),
            None => ("", tail),
        };
        Self::from_exif(Some(fraction), Some(zone))
    }

    /// `time` ('YYYY-MM-DDThh:mm:ss') with the fraction and the zone behind it, as ISO 8601 and XMP write it.
    pub fn iso(&self, time: &str) -> String {
        let fraction = self.sub_sec().map(|s| format!(".{s}")).unwrap_or_default();
        format!("{time}{fraction}{}", self.offset().unwrap_or_default())
    }

    /// Text of the EXIF SubSecTime tags ("37", "05"): the digits after the point without trailing zeros.
    pub fn sub_sec(&self) -> Option<String> {
        let digits = format!("{:09}", self.nanos?);
        let short = digits.trim_end_matches('0');
        Some(if short.is_empty() { "0".into() } else { short.to_string() })
    }

    /// Text of the EXIF OffsetTime tags ("+02:00", "-03:30").
    pub fn offset(&self) -> Option<String> {
        let m = self.utc_offset?;
        Some(format!("{}{:02}:{:02}", if m < 0 { '-' } else { '+' }, m.unsigned_abs() / 60, m.unsigned_abs() % 60))
    }
}

/// What the EXIF date tags say about the capture time `time`, best source first in `stamps`. A stamp counts only when
/// it names the very same second: an editor changes DateTime and its companions, but not the moment of the shot.
pub fn resolve(time: Option<&str>, stamps: &[Stamp]) -> CaptureDetail {
    let Some(time) = time else { return CaptureDetail::default() };
    stamps.iter().filter(|s| s.time.as_deref() == Some(time)).fold(CaptureDetail::default(), |d, s| d.or(s.detail))
}

fn trimmed(s: &str) -> &str {
    s.trim_matches(|c: char| c == '\0' || c.is_whitespace())
}

/// "37" → 370 000 000. Digits beyond nanoseconds are cut off.
fn parse_fraction(s: &str) -> Option<u32> {
    let s = trimmed(s);
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let digits = &s[..s.len().min(9)];
    Some(digits.parse::<u32>().ok()? * 10u32.pow(9 - digits.len() as u32))
}

/// "+02:00", "-0330", "+02", "Z" → minutes east of UTC. `None`: not a zone that exists (−12:00 … +14:00).
fn parse_offset(s: &str) -> Option<i16> {
    let s = trimmed(s);
    if s.eq_ignore_ascii_case("z") {
        return Some(0);
    }
    let sign = match s.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let (h, m) = match s.as_bytes()[1..] {
        [a, b] => ([a, b], [b'0', b'0']),
        [a, b, c, d] | [a, b, b':', c, d] => ([a, b], [c, d]),
        _ => return None,
    };
    let two = |d: [u8; 2]| d.iter().all(u8::is_ascii_digit).then(|| i16::from(d[0] - b'0') * 10 + i16::from(d[1] - b'0'));
    let (h, m) = (two(h)?, two(m)?);
    let v = sign * (h * 60 + m);
    (m < 60 && (-12 * 60..=14 * 60).contains(&v)).then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fractions() {
        let ns = |s: &str| CaptureDetail::from_exif(Some(s), None).nanos;
        assert_eq!(ns("37"), Some(370_000_000));
        assert_eq!(ns("05 "), Some(50_000_000));
        assert_eq!(ns("123\0\0"), Some(123_000_000));
        assert_eq!(ns("1234567899"), Some(123_456_789));
        assert_eq!(ns("00"), Some(0));
        for bad in ["", "   ", "\0", "-1", "3.7", "ab", "٣"] {
            assert_eq!(ns(bad), None, "{bad:?}");
        }
        for (nanos, text) in [(370_000_000, "37"), (50_000_000, "05"), (0, "0"), (123_456_789, "123456789")] {
            assert_eq!(CaptureDetail { nanos: Some(nanos), utc_offset: None }.sub_sec().as_deref(), Some(text));
        }
    }

    #[test]
    fn zones() {
        let z = |s: &str| CaptureDetail::from_exif(None, Some(s)).utc_offset;
        assert_eq!(z("+02:00"), Some(120));
        assert_eq!(z("-03:30\0"), Some(-210));
        assert_eq!(z("+0545"), Some(345));
        assert_eq!(z("+14:00"), Some(840));
        assert_eq!(z("+01"), Some(60));
        assert_eq!((z("Z"), z("+00:00")), (Some(0), Some(0)));
        for bad in ["", "   ", "   :  ", "+25:99", "+15:00", "-13:00", "+02:60", "02:00", "+2:00", "+aa:bb", "UTC", "+02:00:00", "+ü"] {
            assert_eq!(z(bad), None, "{bad:?}");
        }
        for (min, text) in [(120, "+02:00"), (-210, "-03:30"), (0, "+00:00"), (-30, "-00:30")] {
            assert_eq!(CaptureDetail { nanos: None, utc_offset: Some(min) }.offset().as_deref(), Some(text));
        }
    }

    #[test]
    fn iso_tails() {
        let t = |s: &str| (CaptureDetail::from_iso_tail(s).nanos, CaptureDetail::from_iso_tail(s).utc_offset);
        assert_eq!(t(""), (None, None));
        assert_eq!(t(".12+01:00"), (Some(120_000_000), Some(60)));
        assert_eq!(t(".5"), (Some(500_000_000), None));
        assert_eq!(t("Z"), (None, Some(0)));
        assert_eq!(t(".x+25:99"), (None, None));
        let d = CaptureDetail { nanos: Some(370_000_000), utc_offset: Some(-300) };
        assert_eq!(d.iso("2024-05-11T14:03:22"), "2024-05-11T14:03:22.37-05:00");
        assert_eq!(CaptureDetail::default().iso("2024-05-11T14:03:22"), "2024-05-11T14:03:22");
    }

    #[test]
    fn only_the_same_second_counts() {
        let stamp = |t: &str, n: Option<u32>, z: Option<i16>| Stamp { time: Some(t.into()), detail: CaptureDetail { nanos: n, utc_offset: z } };
        let shot = "2024-05-11T14:03:22";
        // DateTimeOriginal names the fraction only; DateTime, unchanged since the shot, the zone
        assert_eq!(resolve(Some(shot), &[stamp(shot, Some(1), None), stamp(shot, Some(2), Some(120))]), CaptureDetail { nanos: Some(1), utc_offset: Some(120) });
        // edited later: DateTime speaks about another moment
        assert_eq!(resolve(Some(shot), &[stamp(shot, None, None), stamp("2024-06-01T10:00:00", Some(2), Some(60))]), CaptureDetail::default());
        assert_eq!(resolve(None, &[Stamp::default()]), CaptureDetail::default());
    }
}
