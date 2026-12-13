//! Texts the computing core hands to the interface (errors, short summaries): the key – the German text, which is
//! also the translation key of the interface – and its named arguments. The core never translates; the interface
//! does it where it shows the text (`crate::show_text` in the app). In the browser the core runs in a module of
//! its own without the language tables, so a translated string could not even be made there.
//!
//! Keys are written with [`key`] or [`text!`](crate::text!) so that the key list of the interface
//! (`scripts/i18n-keys.py`) finds them like `tr(…)`/`trf!(…)`.

use std::borrow::Cow;
use std::fmt;

/// A text for the interface.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Text {
    /// Key plus arguments; `{name}` in the key is filled with the argument `name` (itself a text: a plain value
    /// is a [`Text::Message`], a nested text is translated on its own).
    Key { key: Cow<'static, str>, args: Vec<(Cow<'static, str>, Text)> },
    /// A message of a library underneath (decoder, file system, development): the interface translates it as a
    /// whole where it knows the sentence, otherwise shows it as it is.
    Message(String),
    /// Never translated (file names, numbers).
    Verbatim(String),
    /// A decimal number with `digits` places, shown with the decimal sign of the language.
    Number { value: f64, digits: u8 },
    /// A value already formatted with decimal points (a camera's "f/2.8", "1/60 s · f/4.0"): never translated,
    /// but every `.` is shown with the decimal sign of the language.
    Decimals(String),
    /// Several texts shown one after the other (a message with added remarks).
    Parts(Vec<Text>),
    /// A local date and time without zone, `YYYY-MM-DDTHH:MM` (a camera's clock), shown in the format of the language.
    DateTime(String),
}

/// Marks a fixed key (no arguments) for the key list; returns it unchanged.
pub const fn key(k: &'static str) -> &'static str {
    k
}

/// A job was cancelled (the interface checks it with [`Text::is_cancelled`]).
pub const CANCELLED: Text = Text::of("abgebrochen");

impl Text {
    /// Is this the text of a cancelled job ([`CANCELLED`])?
    pub fn is_cancelled(&self) -> bool {
        self == &CANCELLED
    }
    /// A fixed key without arguments.
    pub const fn of(k: &'static str) -> Text {
        Text::Key { key: Cow::Borrowed(k), args: Vec::new() }
    }
    /// A message of a library underneath ([`Text::Message`]).
    pub fn message(e: impl ToString) -> Text {
        Text::Message(e.to_string())
    }
    /// This text followed by `more` ([`Text::Parts`]); an empty `more` leaves it as it is.
    pub fn then(self, more: Text) -> Text {
        if more.is_empty() {
            return self;
        }
        match self {
            Text::Parts(mut p) => {
                p.push(more);
                Text::Parts(p)
            }
            t => Text::Parts(vec![t, more]),
        }
    }
    /// No text at all (an empty key or message).
    pub fn is_empty(&self) -> bool {
        match self {
            Text::Key { key, .. } => key.is_empty(),
            Text::Message(s) | Text::Verbatim(s) | Text::DateTime(s) | Text::Decimals(s) => s.is_empty(),
            Text::Number { .. } => false,
            Text::Parts(p) => p.iter().all(Text::is_empty),
        }
    }
    /// The text untranslated (German): for the log and for tests.
    pub fn untranslated(&self) -> String {
        match self {
            Text::Key { key, args } => fill(key, args),
            Text::Message(s) | Text::Verbatim(s) | Text::DateTime(s) => s.clone(),
            Text::Number { value, digits } => format!("{value:.*}", *digits as usize).replace('.', ","),
            Text::Decimals(s) => s.replace('.', ","),
            Text::Parts(p) => p.iter().map(Text::untranslated).collect(),
        }
    }
}

/// `template` with every `{name}` replaced by its argument, untranslated (unknown names stay as they are).
pub fn fill(template: &str, args: &[(Cow<'static, str>, Text)]) -> String {
    let mut out = template.to_string();
    for (k, v) in args {
        out = out.replace(&format!("{{{k}}}"), &v.untranslated());
    }
    out
}

/// A value for an argument of [`text!`](crate::text!): a [`Text`] stays itself, anything shown with `Display`
/// becomes a [`Text::Message`]. (`Text` has no `Display` on purpose: it is only shown translated or through
/// [`Text::untranslated`].)
pub trait Arg {
    fn into_text(self) -> Text;
}

impl Arg for Text {
    fn into_text(self) -> Text {
        self
    }
}

impl<T: fmt::Display> Arg for T {
    fn into_text(self) -> Text {
        Text::Message(self.to_string())
    }
}

impl Default for Text {
    fn default() -> Text {
        Text::of("")
    }
}

/// A plain value (a message of a library or a number): shown as it is, translated only as a whole sentence.
impl From<String> for Text {
    fn from(s: String) -> Text {
        Text::Message(s)
    }
}

impl From<&'static str> for Text {
    fn from(k: &'static str) -> Text {
        Text::of(k)
    }
}

/// `text!("Zieldatei: {e}", e = err)`: a [`Text`] with named arguments (see [`Arg`]).
#[macro_export]
macro_rules! text {
    ($k:literal $(, $n:ident = $v:expr)* $(,)?) => {
        $crate::text::Text::Key {
            key: ::std::borrow::Cow::Borrowed($k),
            args: vec![$((::std::borrow::Cow::Borrowed(stringify!($n)), $crate::text::Arg::into_text($v))),*],
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_arguments_stay_apart_until_shown() {
        let t = crate::text!("Zieldatei: {e}", e = "voll");
        assert!(matches!(&t, Text::Key { key, .. } if key == "Zieldatei: {e}"));
        assert_eq!(t.untranslated(), "Zieldatei: voll");
        assert_eq!(Text::Verbatim("a {b}".into()).untranslated(), "a {b}");
        let back: Text = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
        assert_eq!(back, t);
    }
}
