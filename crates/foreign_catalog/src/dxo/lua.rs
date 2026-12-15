//! Parser for the Lua table-literal subset used by DxO `.dop` sidecars. Nothing is executed.
//!
//! Accepted: top-level assignments `Name = value`; values: strings (`"…"`, `'…'`, `[[…]]`, escapes), numbers,
//! `true`/`false`/`nil`, tables `{ … }` with `Name = v`, `["key"] = v`, `[n] = v` or positional entries separated by
//! `,` or `;`; comments `--…` and `--[[…]]`. Any whitespace (tabs too). Nesting and size are limited; every error is
//! a `String`, never a panic.

/// Deepest table nesting accepted.
pub const MAX_DEPTH: usize = 128;

#[derive(Debug, Clone, PartialEq)]
pub enum LuaValue {
    Nil,
    Bool(bool),
    Num(f64),
    Str(String),
    /// Entries in file order; the key is `None` for positional entries.
    Table(Vec<(Option<String>, LuaValue)>),
}

impl LuaValue {
    /// Value of a named field of a table (first occurrence).
    pub fn field(&self, key: &str) -> Option<&LuaValue> {
        match self {
            LuaValue::Table(entries) => entries.iter().find(|(k, _)| k.as_deref() == Some(key)).map(|(_, v)| v),
            _ => None,
        }
    }
    /// Positional entries of a table.
    pub fn items(&self) -> Vec<&LuaValue> {
        match self {
            LuaValue::Table(entries) => entries.iter().filter(|(k, _)| k.is_none()).map(|(_, v)| v).collect(),
            _ => Vec::new(),
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            LuaValue::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_int(&self) -> Option<i64> {
        match self {
            LuaValue::Num(n) if n.is_finite() && n.fract() == 0.0 && n.abs() < 1e15 => Some(*n as i64),
            LuaValue::Str(s) => s.trim().parse().ok(),
            _ => None,
        }
    }
}

/// Parses a chunk of assignments into a table of its names.
pub fn parse(src: &str) -> Result<LuaValue, String> {
    let mut p = Parser { s: src.as_bytes(), i: 0 };
    let mut entries = Vec::new();
    loop {
        p.skip_space()?;
        if p.i >= p.s.len() {
            break;
        }
        if p.eat(b',') || p.eat(b';') {
            continue;
        }
        let name = p.ident().ok_or_else(|| p.err("name expected"))?;
        p.skip_space()?;
        if !p.eat(b'=') {
            return Err(p.err("'=' expected"));
        }
        let v = p.value(0)?;
        entries.push((Some(name), v));
    }
    Ok(LuaValue::Table(entries))
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn err(&self, what: &str) -> String {
        format!("{what} at byte {}", self.i)
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn skip_space(&mut self) -> Result<(), String> {
        loop {
            while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
                self.i += 1;
            }
            if self.s[self.i.min(self.s.len())..].starts_with(b"--") {
                self.i += 2;
                if let Some(level) = self.long_bracket_level() {
                    self.long_string(level)?;
                } else {
                    while self.peek().is_some_and(|c| c != b'\n') {
                        self.i += 1;
                    }
                }
                continue;
            }
            return Ok(());
        }
    }

    fn ident(&mut self) -> Option<String> {
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_') {
            self.i += 1;
        }
        if self.i == start || self.s[start].is_ascii_digit() {
            self.i = start;
            return None;
        }
        Some(String::from_utf8_lossy(&self.s[start..self.i]).into_owned())
    }

    /// At `[` followed by `=`* and `[`: the level (number of `=`), cursor unchanged otherwise.
    fn long_bracket_level(&mut self) -> Option<usize> {
        if self.peek() != Some(b'[') {
            return None;
        }
        let mut j = self.i + 1;
        while self.s.get(j) == Some(&b'=') {
            j += 1;
        }
        if self.s.get(j) == Some(&b'[') {
            let level = j - self.i - 1;
            self.i = j + 1;
            Some(level)
        } else {
            None
        }
    }

    fn long_string(&mut self, level: usize) -> Result<String, String> {
        let mut close = vec![b']'];
        close.extend(std::iter::repeat_n(b'=', level));
        close.push(b']');
        let rest = &self.s[self.i..];
        let end = rest.windows(close.len()).position(|w| w == close.as_slice()).ok_or_else(|| self.err("unclosed long string"))?;
        let text = String::from_utf8_lossy(&rest[..end]).into_owned();
        self.i += end + close.len();
        Ok(text)
    }

    fn quoted(&mut self, q: u8) -> Result<String, String> {
        self.i += 1;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let c = self.peek().ok_or_else(|| self.err("unclosed string"))?;
            self.i += 1;
            if c == q {
                break;
            }
            if c == b'\n' {
                return Err(self.err("line break in string"));
            }
            if c != b'\\' {
                out.push(c);
                continue;
            }
            let e = self.peek().ok_or_else(|| self.err("unclosed string"))?;
            self.i += 1;
            match e {
                b'n' => out.push(b'\n'),
                b't' => out.push(b'\t'),
                b'r' => out.push(b'\r'),
                b'a' | b'b' | b'f' | b'v' => {}
                b'0'..=b'9' => {
                    let mut n = (e - b'0') as u32;
                    for _ in 0..2 {
                        match self.peek() {
                            Some(d @ b'0'..=b'9') => {
                                n = n * 10 + (d - b'0') as u32;
                                self.i += 1;
                            }
                            _ => break,
                        }
                    }
                    out.push(n.min(255) as u8);
                }
                other => out.push(other),
            }
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    fn number(&mut self) -> Result<f64, String> {
        let start = self.i;
        if matches!(self.peek(), Some(b'-' | b'+')) {
            self.i += 1;
        }
        while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || c == b'.' || ((c == b'-' || c == b'+') && matches!(self.s[self.i - 1], b'e' | b'E'))) {
            self.i += 1;
        }
        let t = std::str::from_utf8(&self.s[start..self.i]).map_err(|_| self.err("bad number"))?;
        if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
            return i64::from_str_radix(hex, 16).map(|v| v as f64).map_err(|_| self.err("bad number"));
        }
        t.parse::<f64>().map_err(|_| self.err("bad number"))
    }

    fn value(&mut self, depth: usize) -> Result<LuaValue, String> {
        self.skip_space()?;
        match self.peek() {
            None => Err(self.err("value expected")),
            Some(b'"') => self.quoted(b'"').map(LuaValue::Str),
            Some(b'\'') => self.quoted(b'\'').map(LuaValue::Str),
            Some(b'{') => self.table(depth + 1),
            Some(b'[') => match self.long_bracket_level() {
                Some(level) => self.long_string(level).map(LuaValue::Str),
                None => Err(self.err("unexpected '['")),
            },
            Some(c) if c.is_ascii_digit() || c == b'-' || c == b'+' || c == b'.' => self.number().map(LuaValue::Num),
            Some(_) => match self.ident().as_deref() {
                Some("true") => Ok(LuaValue::Bool(true)),
                Some("false") => Ok(LuaValue::Bool(false)),
                Some("nil") => Ok(LuaValue::Nil),
                _ => Err(self.err("value expected")),
            },
        }
    }

    fn table(&mut self, depth: usize) -> Result<LuaValue, String> {
        if depth > MAX_DEPTH {
            return Err(self.err("tables nested too deep"));
        }
        self.i += 1; // '{'
        let mut entries = Vec::new();
        loop {
            self.skip_space()?;
            match self.peek() {
                None => return Err(self.err("unclosed table")),
                Some(b'}') => {
                    self.i += 1;
                    return Ok(LuaValue::Table(entries));
                }
                Some(b',' | b';') => {
                    self.i += 1;
                    continue;
                }
                _ => {}
            }
            // key forms: Name = v | ["key"] = v | [n] = v | v
            let save = self.i;
            if let Some(name) = self.ident() {
                self.skip_space()?;
                if self.eat(b'=') {
                    let v = self.value(depth)?;
                    entries.push((Some(name), v));
                    continue;
                }
                self.i = save;
            } else if self.peek() == Some(b'[') && !matches!(self.s.get(self.i + 1), Some(b'[' | b'=')) {
                self.i += 1;
                let key = self.value(depth)?;
                self.skip_space()?;
                if !self.eat(b']') {
                    return Err(self.err("']' expected"));
                }
                self.skip_space()?;
                if !self.eat(b'=') {
                    return Err(self.err("'=' expected"));
                }
                let v = self.value(depth)?;
                let key = match key {
                    LuaValue::Str(s) => s,
                    LuaValue::Num(n) => n.to_string(),
                    _ => return Err(self.err("unsupported key")),
                };
                entries.push((Some(key), v));
                continue;
            }
            let v = self.value(depth)?;
            entries.push((None, v));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_subset() {
        let v = parse("Sidecar = {\n\tA = \"x\\\"y\",\n\tB = { 1, -2.5e1, 'q' ; true, nil },\n\t[\"C\"] = [[long]], -- comment\n\tD = {\n}\n,\n}\n").unwrap();
        let s = v.field("Sidecar").unwrap();
        assert_eq!(s.field("A").unwrap().as_str(), Some("x\"y"));
        assert_eq!(s.field("B").unwrap().items().len(), 5);
        assert_eq!(s.field("B").unwrap().items()[1], &LuaValue::Num(-25.0));
        assert_eq!(s.field("C").unwrap().as_str(), Some("long"));
    }

    #[test]
    fn errors_not_panics() {
        for bad in ["", "A", "A =", "A = {", "A = \"x", "A = { [ }", "A = {{{", "= 1", "A = 0x", "A = [==[ x", "A = { B = }", "A = \"\\"] {
            let _ = parse(bad);
        }
        let deep = "A = ".to_string() + &"{".repeat(1000) + &"}".repeat(1000);
        assert!(parse(&deep).is_err());
        assert!(parse("A = 1").is_ok());
    }
}
