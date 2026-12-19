//! Atmosphere ("Atmosphäre" in the Edit panel): the settings of the fog. The fog itself is computed by [`crate::fog`]
//! (a physical medium on scene-linear light, before the tone regulators); this module holds the settings type that is
//! stored with the photo, and the questions the stages ask about it.
//!
//! The far-ness comes from the raw disparity of the depth estimate, stored as a 16-bit raster in the mask space (like
//! the rasters of the depth masks, see `masks::raster`: 65535 = nearest, 0 = farthest, scaled between the 1 % and
//! 99 % quantile of the photo; the nearness ranks of the masks would spread the distances evenly and are no distance).
//!
//! **Hidden in 1.11** (user decision): the section is not shown unless the experimental switch `atmosphere` is on
//! ([`crate::experimental`]: `GRAINEO_EXPERIMENTAL=atmosphere` or `"experimental": ["atmosphere"]` in `settings.json`).
//! Without the switch the fog is not effective either: [`active`] is false, so no stage computes it, even for a photo
//! that carries fog settings (test data only: the field is unpublished). The settings keep being read and written
//! unchanged (reader format 4), so switching the feature on later needs nothing else.

use crate::{Settings, View};

/// Name of the hidden switch ([`crate::experimental`]).
pub const EXPERIMENT: &str = "atmosphere";

/// Atmosphere settings; stored only when they differ from the default.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Atmosphere {
    /// Amount 0 … 1 (0 = off): concentration of the fog (it sits in the exponent of the transmission)
    pub amount: f32,
    /// Density 0 … 1 (goes in squared)
    pub density: f32,
    /// Fog start 0 … 0.95: where the fog begins (steered evenly in the logarithm of the distance)
    pub start: f32,
    /// Onset 0 … 1: how softly the fog begins (width of the ramp), and how strong the banks vary
    pub onset: f32,
    /// Colour of the fog: albedo in linear Rec. 2020; the fog light is this colour times the median brightness
    pub color: [f32; 3],
    /// Variation 0 … 1: banks of fog of different density along the line of sight
    pub variation: f32,
    /// Bank size 0 … 1
    pub bank_size: f32,
    /// Light glow 0 … 1: the lamps of the photo glow in the fog
    pub glow: f32,
    /// Ground fog 0 … 1: denser low in the picture and far away
    pub ground: f32,
    /// With the distance of the scene (otherwise a veil of equal density)
    pub depth: bool,
    /// Seed of the banks (0: derived from the name of the depth map)
    pub seed: u32,
    /// Name of the raster with the raw disparity of this photo (empty: not computed yet)
    pub depth_map: String,
}

impl Default for Atmosphere {
    fn default() -> Self {
        Atmosphere {
            amount: 0.0,
            density: 0.55,
            start: 0.23,
            onset: 0.70,
            color: [0.82, 0.87, 0.92],
            variation: 0.30,
            bank_size: 0.65,
            glow: 0.50,
            ground: 0.0,
            depth: true,
            seed: 0,
            depth_map: String::new(),
        }
    }
}

impl Atmosphere {
    pub fn is_default(&self) -> bool {
        *self == Atmosphere::default()
    }

    /// Does the fog need the depth map and not have it: none computed yet, or the named raster is gone (a restored
    /// backup without rasters, another computer)? Then it has to be computed again; until then the photo shows no fog.
    pub fn waits_for_depth(&self) -> bool {
        self.amount > 0.0 && self.depth && (self.depth_map.is_empty() || masks::raster::resolve_depth(&self.depth_map).is_none())
    }

    /// The seed of the banks: the stored one, else a hash of the name of the depth map (the same photo shows the same
    /// banks, another photo others).
    pub fn bank_seed(&self) -> u32 {
        if self.seed != 0 {
            return self.seed;
        }
        let mut h: u32 = 0x811c_9dc5;
        for b in self.depth_map.bytes() {
            h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
        }
        h ^ 0x5bd1_e995
    }
}

/// Name of the sky mask raster the photo already has (a "sky" scene leaf of its local adjustments with a computed
/// raster).
fn sky_id(s: &Settings) -> Option<String> {
    let doc = s.local.as_ref()?;
    let mut found: Option<String> = None;
    for layer in &doc.layers {
        layer.mask.visit(&mut |m| {
            if let masks::Mask::Raster { raster, source: masks::raster::RasterSource::Scene { part }, .. } = m {
                if part == "sky" && !raster.is_empty() && found.is_none() {
                    found = Some(raster.clone());
                }
            }
        });
    }
    found
}

/// The sky mask of the photo (only read, never computed here; the fog estimates the sky where there is none).
pub fn sky_mask(s: &Settings) -> Option<crate::fog::SkyMask> {
    let r = masks::raster::resolve(&sky_id(s)?)?;
    let data = r.data.iter().map(|&v| f32::from(v) / 255.0).collect();
    Some(crate::fog::SkyMask { width: r.width as usize, height: r.height as usize, data })
}

/// Name of the field a settings state needs: the depth map and the sky mask it is made from.
pub fn field_key(s: &Settings) -> String {
    let depth = if s.atmosphere.depth { s.atmosphere.depth_map.as_str() } else { "" };
    format!("{depth}|{}", sky_id(s).unwrap_or_default())
}

/// Does the stage change anything for these settings? (Cheap: no raster lookup.)
pub fn active(s: &Settings) -> bool {
    crate::experimental::enabled(EXPERIMENT) && s.view == View::Developed && s.atmosphere.amount > 0.0 && (!s.atmosphere.depth || !s.atmosphere.depth_map.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without the switch nothing of the fog is effective, whatever the photo stores.
    #[test]
    fn hidden_without_the_switch() {
        let mut s = Settings::default();
        s.atmosphere = Atmosphere { amount: 1.0, depth: false, ..Atmosphere::default() };
        assert!(!active(&s));
        crate::experimental::with(&[EXPERIMENT], || assert!(active(&s)));
    }

    #[test]
    fn default_is_off_and_not_stored() {
        assert!(Atmosphere::default().is_default());
        assert!(!active(&Settings::default()));
        let j = serde_json::to_string(&Settings::default()).unwrap();
        assert!(!j.contains("atmosphere"), "{j}");
    }

    /// A photo without atmosphere stores and reads exactly as before the field existed; the reader format only rises
    /// with the field in use.
    #[test]
    fn settings_without_atmosphere_are_unchanged() {
        let s = Settings { exposure: 0.3, ..Settings::default() };
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains("atmosphere"));
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert!(back.atmosphere.is_default() && !back.needs_reader_format_111());
        let mut on = s.clone();
        on.atmosphere.amount = 0.2;
        assert_eq!(on.reader_format(), Some(4));
        assert!(serde_json::to_string(&on).unwrap().starts_with(r#"{"readerFormat":4,"#));
        let mut off = s;
        off.bypass.atmosphere = true;
        assert_eq!(off.reader_format(), Some(4));
        // a photo that stays at 1.8 fields keeps 3
        let mut n18 = Settings::default();
        n18.glow.amount = 0.4;
        assert_eq!(n18.reader_format(), Some(3));
    }

    #[test]
    fn waits_until_the_depth_map_is_there() {
        crate::experimental::with(&[EXPERIMENT], waits_until_the_depth_map_is_there_on)
    }

    fn waits_until_the_depth_map_is_there_on() {
        use std::sync::Arc;
        let mut s = Settings::default();
        s.atmosphere = Atmosphere { amount: 1.0, ..Atmosphere::default() };
        assert!(s.atmosphere.waits_for_depth() && !active(&s));
        // named, but the raster is gone: still waiting (computed again), the image stays as it is meanwhile
        s.atmosphere.depth_map = format!("sha256:{}", "e".repeat(64));
        assert!(active(&s) && s.atmosphere.waits_for_depth());
        let id = masks::raster::remember_depth(Arc::new(masks::DepthData { width: 2, height: 2, data: vec![0, 1, 2, 3] }));
        s.atmosphere.depth_map = id;
        assert!(active(&s) && !s.atmosphere.waits_for_depth());
        s.atmosphere.depth = false;
        s.atmosphere.depth_map.clear();
        assert!(active(&s));
    }

    #[test]
    fn the_bank_seed_follows_the_depth_map() {
        let a = Atmosphere { depth_map: "sha256:aa".into(), ..Atmosphere::default() };
        let b = Atmosphere { depth_map: "sha256:bb".into(), ..Atmosphere::default() };
        assert_ne!(a.bank_seed(), b.bank_seed());
        assert_eq!(Atmosphere { seed: 7, ..a }.bank_seed(), 7);
    }
}
