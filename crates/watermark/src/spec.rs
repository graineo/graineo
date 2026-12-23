//! The settings of a watermark: what a preset stores and what the export window edits.

use serde::{Deserialize, Serialize};

/// A value of an enum field that this version does not know (written by a later one) reads as the field's default
/// instead of failing the whole preset or template.
fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Lenient<T> {
        Known(T),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Lenient::<T>::deserialize(d)? {
        Lenient::Known(v) => v,
        Lenient::Other(_) => T::default(),
    })
}

/// Text or image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    #[default]
    Text,
    Image,
}

/// Colour of the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Color {
    #[default]
    White,
    Black,
    Custom([u8; 3]),
}

impl Color {
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Color::White => [255; 3],
            Color::Black => [0; 3],
            Color::Custom(c) => c,
        }
    }
}

/// Cut of the font: the weights and the italic that the shipped families and most system families have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Style {
    Light,
    #[default]
    Regular,
    Bold,
    /// the italic of the regular weight
    Italic,
}

impl Style {
    pub const ALL: [Style; 4] = [Style::Light, Style::Regular, Style::Bold, Style::Italic];
}

/// A watermark as the user sets it. Sizes are shares of the short edge of the image, so the same watermark looks the
/// same at every export size and in landscape and portrait.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Spec {
    pub on: bool,
    #[serde(deserialize_with = "lenient")]
    pub kind: Kind,
    /// the text with placeholders (`{year}`, see [`crate::text`])
    pub text: String,
    /// file name of the image inside the watermark images folder; empty: none chosen
    pub image: String,
    /// 0 … 8, row by row from the top left (4 = centre)
    pub anchor: u8,
    /// text height (font size) in % of the short edge
    pub text_size: f32,
    /// long side of the image in % of the short edge
    pub image_size: f32,
    /// 0 … 100
    pub opacity: f32,
    /// [`crate::fonts`] id: `plex-sans`, `plex-sans-condensed`, `plex-serif`, `plex-mono` or `system:<family>`
    pub font: String,
    /// cut of the font; a family without it draws the regular one (presets from before the field: regular)
    #[serde(deserialize_with = "lenient")]
    pub style: Style,
    #[serde(deserialize_with = "lenient")]
    pub color: Color,
    pub shadow: bool,
    /// distance to the edge in % of the short edge
    pub inset: f32,
    /// degrees, clockwise on the screen
    pub rotation: f32,
    /// repeat over the whole image (proofs)
    pub tiled: bool,
}

impl Default for Spec {
    fn default() -> Spec {
        Spec { on: false, kind: Kind::Text, text: "{c} {year} {creator}".into(), image: String::new(), anchor: 8, text_size: 3.0, image_size: 20.0, opacity: 70.0, font: crate::fonts::DEFAULT.into(), style: Style::Regular, color: Color::White, shadow: true, inset: 2.0, rotation: 0.0, tiled: false }
    }
}

impl Spec {
    /// Does it draw anything for this setting (on, and a text or an image chosen)?
    pub fn active(&self) -> bool {
        self.on
            && match self.kind {
                Kind::Text => !self.text.trim().is_empty(),
                Kind::Image => !self.image.is_empty(),
            }
    }

    /// Keep every value in its range (a hand-edited file).
    pub fn clamped(mut self) -> Spec {
        self.anchor = self.anchor.min(8);
        self.text_size = self.text_size.clamp(0.5, 30.0);
        self.image_size = self.image_size.clamp(1.0, 100.0);
        self.opacity = self.opacity.clamp(0.0, 100.0);
        self.inset = self.inset.clamp(0.0, 20.0);
        self.rotation = self.rotation.clamp(-180.0, 180.0);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_reads_old_files() {
        let s = Spec { on: true, color: Color::Custom([1, 2, 3]), rotation: -30.0, tiled: true, ..Spec::default() };
        let j = serde_json::to_string(&s).unwrap();
        assert!(j.contains("\"textSize\"") && j.contains("\"custom\""), "{j}");
        assert_eq!(serde_json::from_str::<Spec>(&j).unwrap(), s);
        // missing fields take the defaults
        let a: Spec = serde_json::from_str(r#"{"on":true,"anchor":2}"#).unwrap();
        assert!(a.on && a.anchor == 2 && a.opacity == 70.0);
    }

    #[test]
    fn a_value_from_a_later_version_resets_that_field_only() {
        let a: Spec = serde_json::from_str(r#"{"on":true,"anchor":2,"kind":"video","color":"neon","style":{"x":1},"opacity":40}"#).unwrap();
        assert!(a.on && a.anchor == 2 && a.opacity == 40.0);
        assert_eq!((a.kind, a.color, a.style), (Kind::Text, Color::White, Style::Regular));
        let b: Spec = serde_json::from_str(r#"{"kind":"image","color":{"custom":[1,2,3]},"style":"bold"}"#).unwrap();
        assert_eq!((b.kind, b.color, b.style), (Kind::Image, Color::Custom([1, 2, 3]), Style::Bold));
    }

    #[test]
    fn needs_text_or_image() {
        assert!(!Spec::default().active());
        assert!(Spec { on: true, ..Spec::default() }.active());
        assert!(!Spec { on: true, text: " ".into(), ..Spec::default() }.active());
        assert!(!Spec { on: true, kind: Kind::Image, ..Spec::default() }.active());
        assert!(Spec { on: true, kind: Kind::Image, image: "a.png".into(), ..Spec::default() }.active());
    }

    #[test]
    fn clamps_out_of_range_values() {
        let s = Spec { anchor: 99, opacity: 500.0, text_size: 0.0, ..Spec::default() }.clamped();
        assert_eq!((s.anchor, s.opacity, s.text_size), (8, 100.0, 0.5));
    }
}
