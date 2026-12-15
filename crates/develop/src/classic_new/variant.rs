//! Classic chain: what the variant of the development decides ([`RenderVariant`]). Each decision is one named
//! building block here, the steps ask it instead of branching on the variant themselves; the standard variant
//! answers exactly what the chain did before variants existed.
//!
//! "Foveon 2003" (`RenderVariant::Foveon2003`) differs from the standard in these places:
//! - [`NeutralSource`]: the automatic white balance takes the neutral point the camera stored, instead of
//!   estimating one from the image,
//! - [`edge_guided_colour`]: below ISO 400 no edge-guided colour smoothing (only its overall gain is kept),
//! - the detail step: another low-pass kernel and another middle-layer correction ([`super::detail`]),
//! - the output step: another tone curve shoulder, the colour space change as one linear matrix and a soft toe, another
//!   output curve ([`super::output::Form`]).

use crate::RenderVariant;

/// Where the automatic white balance (white balance setting "Auto") gets its neutral point from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NeutralSource {
    /// estimated from the image (grey search); the stored point stays where no estimate is usable
    Image,
    /// the neutral point the camera stored
    Stored,
}

pub fn neutral_source(v: RenderVariant) -> NeutralSource {
    match v {
        RenderVariant::Standard => NeutralSource::Image,
        RenderVariant::Foveon2003 => NeutralSource::Stored,
    }
}

/// Does the chain run the edge-guided colour smoothing (log-ratio reconstruction) below ISO 400?
pub fn edge_guided_colour(v: RenderVariant) -> bool {
    v == RenderVariant::Standard
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_standard_keeps_the_previous_chain() {
        assert_eq!(neutral_source(RenderVariant::Standard), NeutralSource::Image);
        assert!(edge_guided_colour(RenderVariant::Standard));
        assert_eq!(neutral_source(RenderVariant::Foveon2003), NeutralSource::Stored);
        assert!(!edge_guided_colour(RenderVariant::Foveon2003));
    }
}
