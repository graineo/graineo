//! XML text escaping and unescaping, the single owner for all hand-written XMP/XML reading and writing.
//!
//! Reading decodes the five named entities and numeric character references (`&#10;`, `&#xA;`, `&#233;` …) in one
//! pass, so `&amp;#xA;` stays the literal text `&#xA;`. Invalid references stay unchanged. Line breaks are
//! normalized to `\n` (raw CRLF/CR as XML parsers do, and also encoded ones like `&#xD;&#xA;`).
//!
//! Writing: element content keeps raw line breaks (they survive XML parsing); attribute values encode `\n`, `\r`
//! and `\t` as character references, because parsers normalize raw whitespace in attributes to spaces.

/// Decode named entities and numeric character references; line breaks become `\n`.
pub fn unescape(s: &str) -> String {
    if !s.contains('&') && !s.contains('\r') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        match rest.find(';').filter(|&e| e <= 12).and_then(|e| decode_entity(&rest[1..e]).map(|c| (c, e))) {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    if out.contains('\r') {
        out = out.replace("\r\n", "\n").replace('\r', "\n");
    }
    out
}

/// One entity body without `&` and `;`: `amp`, `#10`, `#xA` …; `None` when not valid.
fn decode_entity(body: &str) -> Option<char> {
    match body {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            let num = body.strip_prefix('#')?;
            let code = match num.strip_prefix(['x', 'X']) {
                Some(h) if !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit()) => u32::from_str_radix(h, 16).ok()?,
                None if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) => num.parse().ok()?,
                _ => return None,
            };
            // XML 1.0 allows no NUL; other control characters are kept as written
            char::from_u32(code).filter(|&c| c != '\0')
        }
    }
}

/// Escape text for element content (line breaks stay raw).
pub fn escape_text(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Escape text for an attribute value in double quotes (line breaks and tabs as character references).
pub fn escape_attr(s: &str) -> String {
    escape_text(s).replace('\r', "&#xD;").replace('\n', "&#xA;").replace('\t', "&#x9;")
}

/// Repair a stored text that still holds encoded line breaks or tabs (`&#xA;`, `&#10;`, `&#xD;`, `&#x9;` …) from
/// earlier readers that missed numeric references; `None` when nothing changes. Only these whitespace references
/// are decoded (no other entities), so the repair is safe for texts that never went through XML and idempotent.
pub fn repair_encoded_breaks(s: &str) -> Option<String> {
    if !s.contains("&#") {
        return None;
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    let mut changed = false;
    while let Some(i) = rest.find("&#") {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let c = rest.find(';').filter(|&e| e <= 8).and_then(|e| decode_entity(&rest[1..e]).map(|c| (c, e)));
        match c {
            Some((c @ ('\n' | '\r' | '\t'), e)) => {
                out.push(c);
                rest = &rest[e + 1..];
                changed = true;
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    changed.then(|| out.replace("\r\n", "\n").replace('\r', "\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_references() {
        assert_eq!(unescape("a&#xA;b&#10;c&#x9;d&#233;&#xE9;"), "a\nb\nc\td\u{e9}\u{e9}");
        assert_eq!(unescape("a&#xD;&#xA;b&#13;c"), "a\nb\nc");
        assert_eq!(unescape("a\r\nb\rc"), "a\nb\nc");
    }

    #[test]
    fn no_double_decoding() {
        assert_eq!(unescape("&amp;#xA;"), "&#xA;");
        assert_eq!(unescape("&amp;amp;"), "&amp;");
        assert_eq!(unescape("&lt;b&gt; &quot;x&quot; &apos;"), "<b> \"x\" '");
    }

    #[test]
    fn invalid_references_stay() {
        for s in ["&#;", "&#x;", "&#xZZ;", "&#0;", "&#xD800;", "&#x110000;", "&nbsp;", "a & b", "&#10", "&"] {
            assert_eq!(unescape(s), s, "{s}");
        }
    }

    #[test]
    fn round_trip() {
        let v = "Zeile 1\nZeile 2\tTab & <x> \"q\" &#xA;";
        assert_eq!(unescape(&escape_text(v)), v);
        let a = escape_attr(v);
        assert!(!a.contains('\n') && !a.contains('\t'), "{a}");
        assert_eq!(unescape(&a), v);
    }

    #[test]
    fn repair() {
        assert_eq!(repair_encoded_breaks("Cattle&#xA;Kingdom&#10;x&#xD;&#xA;y").as_deref(), Some("Cattle\nKingdom\nx\ny"));
        assert_eq!(repair_encoded_breaks("A &amp; B &#233;"), None);
        assert_eq!(repair_encoded_breaks("plain"), None);
        let once = repair_encoded_breaks("a&#x9;b").unwrap();
        assert_eq!(repair_encoded_breaks(&once), None);
    }
}
