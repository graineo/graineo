//! Calibrated noise of Foveon bases for the joint wavelet denoising ([`crate::foveon_wavelet`]).
//!
//! The wavelet stage measures the noise of every level on the photo itself. On detailed photos at low ISO that
//! measurement takes texture for noise (an ISO 100 leaf lost its saturation). This table bounds it: per sensor family,
//! level and channel the noise of Sigma's base (`nr = (0, 2)`, the stage's input) follows
//! `(σ / white)² = a · Y/white + b`, with `(a, b)` fitted at calibrated ISOs (where noise dominates the measurement),
//! interpolated between them and extrapolated by the sensor law (shot noise variance ∝ gain, read noise variance ∝
//! gain²). The stage uses the measured noise, capped at a margin above this one.

use std::path::Path;

use crate::foveon_wavelet::{ModelNoise, LEVELS};

/// Sensor families with their own calibration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// DP1/DP2/DP3 Merrill, SD1 (Merrill)
    Merrill,
    /// dp0/dp1/dp2/dp3 Quattro
    DpQuattro,
    /// sd Quattro (APS-C, same sensor generation as the dp Quattro, own preparation path with binning)
    SdQuattro,
    /// sd Quattro H (APS-H)
    SdQuattroH,
}

/// Family and capture ISO of a photo (camera data only, no decoding); `None` for Classic or unknown cameras.
pub fn for_photo(path: &Path) -> Option<(Family, f32)> {
    // remembered per path (asked for every base of the stage; reading the camera data costs a file open)
    static KNOWN: std::sync::Mutex<Vec<(std::path::PathBuf, Option<(Family, f32)>)>> = std::sync::Mutex::new(Vec::new());
    if let Some(e) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|e| e.0 == path) {
        return e.1;
    }
    // a file that could not be opened (network share away) is asked again next time
    let Some(r) = read_photo(path) else { return None };
    let mut k = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if k.len() >= 256 {
        k.drain(..128);
    }
    k.push((path.to_path_buf(), r));
    r
}

/// `None`: the file could not be read; `Some(None)`: read, but no calibrated camera.
fn read_photo(path: &Path) -> Option<Option<(Family, f32)>> {
    let file = x3f::X3fFile::open(path).ok()?;
    let props = file.properties().ok()?;
    Some(classify(&file, &props))
}

fn classify(file: &x3f::X3fFile, props: &x3f::PropList) -> Option<(Family, f32)> {
    if file.is_classic() {
        return None;
    }
    let model = props.get("CAMMODEL").unwrap_or("").to_ascii_lowercase();
    // without a readable ISO: uncalibrated (not "ISO 100", which would switch the stage off)
    let iso: f32 = props.get("ISO").and_then(|s| s.trim().parse().ok())?;
    let family = if model.contains("merrill") || model.contains("sd1") {
        Family::Merrill
    } else if model.contains("sd quattro h") {
        Family::SdQuattroH
    } else if model.contains("sd quattro") {
        Family::SdQuattro
    } else if file.is_quattro() {
        Family::DpQuattro
    } else {
        return None;
    };
    Some((family, iso))
}

/// Calibration points of a family: capture ISO and `(a, b)` per level and channel at that ISO.
type Anchor = (f32, ModelNoise);

/// The calibrated noise of `family` at `iso` (`None`: no calibration, the measurement alone decides). Between two
/// calibrated ISOs `a` and `b` are interpolated in log–log; outside they follow the sensor law from the nearest
/// calibrated ISO (`a ∝ g`, `b ∝ g²`), which below the lowest point gives less noise than Sigma's ISO-dependent
/// noise reduction leaves – deliberately: at low ISO the stage should change little.
pub fn expected(family: Family, iso: f32) -> Option<ModelNoise> {
    let anchors = anchors(family);
    let (first, last) = (anchors.first()?, anchors.last()?);
    let scale = |base: &Anchor, iso: f32| -> ModelNoise {
        let g = iso.max(50.0) / base.0;
        base.1.map(|lv| lv.map(|[a, b]| [a * g, b * g * g]))
    };
    // read noise: the fits of ISO 800 often end at b = 0 (bright bins dominate), which would leave the dark bins of
    // ISO 200–800 almost undenoised (the cap goes to 0 there). Floor: the shot-noise variance at 0.2 % of white
    let floored = |m: ModelNoise| -> ModelNoise { m.map(|lv| lv.map(|[a, b]| [a, b.max(a * DARK)])) };
    if iso <= first.0 {
        return Some(floored(scale(first, iso)));
    }
    if iso >= last.0 {
        return Some(floored(scale(last, iso)));
    }
    let i = anchors.iter().position(|a| a.0 >= iso)?;
    let (lo, hi) = (&anchors[i - 1], &anchors[i]);
    let t = (iso / lo.0).ln() / (hi.0 / lo.0).ln();
    let mut out = lo.1;
    for l in 0..LEVELS {
        for c in 0..3 {
            for k in 0..2 {
                out[l][c][k] = (lo.1[l][c][k].ln() * (1.0 - t) + hi.1[l][c][k].ln() * t).exp();
            }
        }
    }
    Some(floored(out))
}

/// Brightness (relative to white) at which the read noise is assumed to equal the shot noise, at least.
const DARK: f32 = 0.002;

/// Fitted per photo to the levels' measurements (bins whose value lies more than 1.6× in variance above the fit are
/// texture and dropped, four rounds), median per value over the photos at the same ISO. Photos (review and sample
/// galleries, no people): Merrill ISO 800 DP2/DP3/SD1, ISO 6400 DP1/DP2/DP3/SD1; dp Quattro ISO 800 dp1/dp3, ISO 1600
/// dp0, ISO 6400 dp0/dp1/dp2; sd Quattro ISO 6400; sd Quattro H ISO 6400. Tool: `graineo-dev fw-base … --fw=0.5` with
/// `GRAINEO_FW_REPORT`.
fn anchors(family: Family) -> &'static [Anchor] {
    match family {
        Family::Merrill => &[
            (800.0, [
                [[8.835e-05, 1.000e-12], [9.410e-11, 1.589e-11], [1.072e-09, 1.521e-10]],
                [[2.020e-05, 1.000e-12], [1.625e-10, 1.149e-11], [3.726e-09, 8.911e-11]],
                [[3.926e-06, 1.000e-12], [1.000e-14, 1.521e-11], [1.785e-09, 1.025e-10]],
                [[1.671e-06, 1.468e-10], [7.388e-09, 3.801e-11], [9.861e-09, 2.325e-10]],
                [[1.940e-07, 6.214e-10], [9.470e-08, 9.160e-11], [1.265e-07, 8.596e-10]],
                [[9.867e-06, 1.000e-12], [9.279e-07, 1.000e-12], [4.846e-06, 3.801e-09]],
                [[2.579e-05, 1.000e-12], [2.937e-06, 6.112e-10], [1.355e-05, 2.659e-08]],
            ]),
            (6400.0, [
                [[4.330e-04, 1.000e-12], [2.079e-04, 1.000e-12], [9.450e-04, 1.000e-12]],
                [[5.905e-05, 1.000e-12], [3.172e-05, 1.000e-12], [8.695e-05, 1.335e-08]],
                [[1.398e-05, 1.000e-12], [7.053e-06, 1.821e-10], [3.225e-05, 3.714e-09]],
                [[5.703e-06, 1.000e-12], [3.023e-06, 1.000e-12], [1.768e-05, 1.000e-12]],
                [[5.528e-06, 1.000e-12], [4.114e-06, 1.000e-12], [2.386e-05, 1.000e-12]],
                [[7.109e-06, 3.027e-08], [1.110e-05, 1.000e-12], [6.794e-05, 2.743e-09]],
                [[1.326e-04, 7.935e-10], [2.403e-05, 1.692e-09], [1.227e-04, 9.597e-08]],
            ]),
        ],
        Family::DpQuattro => &[
            (800.0, [
                [[9.334e-05, 1.161e-07], [1.109e-07, 1.152e-10], [1.451e-07, 1.168e-09]],
                [[2.104e-05, 1.451e-08], [1.058e-07, 2.599e-11], [1.216e-07, 4.703e-10]],
                [[1.052e-05, 3.608e-09], [8.942e-08, 6.523e-10], [4.809e-07, 5.652e-10]],
                [[1.291e-05, 1.524e-09], [6.945e-07, 2.458e-11], [1.423e-06, 1.090e-10]],
                [[8.234e-05, 3.183e-10], [9.180e-07, 9.939e-10], [4.468e-06, 1.165e-10]],
                [[1.573e-04, 2.704e-07], [1.082e-05, 6.782e-09], [1.677e-05, 1.000e-12]],
                [[4.148e-04, 7.307e-07], [4.565e-05, 1.000e-12], [3.056e-05, 5.864e-08]],
            ]),
            (1600.0, [
                [[2.794e-04, 1.000e-12], [8.943e-09, 1.596e-10], [2.535e-08, 3.249e-10]],
                [[4.518e-05, 1.000e-12], [6.618e-09, 3.025e-11], [1.986e-08, 6.274e-11]],
                [[1.553e-05, 1.000e-12], [5.072e-08, 1.000e-12], [1.587e-07, 1.000e-12]],
                [[5.650e-06, 1.000e-12], [1.822e-07, 1.000e-12], [1.492e-07, 9.859e-11]],
                [[1.000e-14, 4.086e-09], [7.921e-07, 1.000e-12], [4.800e-07, 2.531e-10]],
                [[1.000e-14, 8.403e-09], [3.243e-06, 1.000e-12], [6.863e-06, 1.000e-12]],
                [[2.532e-05, 1.000e-12], [9.061e-06, 1.262e-09], [4.658e-05, 1.000e-12]],
            ]),
            (6400.0, [
                [[4.579e-04, 1.000e-12], [3.267e-09, 4.213e-10], [3.371e-08, 7.098e-10]],
                [[4.758e-05, 1.000e-12], [6.184e-09, 2.297e-10], [6.722e-08, 2.115e-10]],
                [[1.425e-05, 1.000e-12], [9.796e-08, 5.428e-10], [1.680e-07, 1.000e-12]],
                [[5.968e-06, 4.347e-09], [6.678e-07, 1.491e-09], [7.360e-07, 2.601e-09]],
                [[4.059e-06, 1.050e-08], [1.030e-07, 4.664e-09], [1.000e-14, 1.182e-08]],
                [[2.719e-06, 1.001e-08], [3.792e-07, 1.529e-08], [1.367e-05, 3.400e-09]],
                [[1.175e-05, 7.903e-09], [1.252e-05, 1.000e-12], [5.283e-05, 1.000e-12]],
            ]),
        ],
        Family::SdQuattro => &[
            (6400.0, [
                [[1.508e-03, 1.000e-12], [1.832e-10, 1.132e-09], [9.766e-10, 3.145e-09]],
                [[2.024e-04, 2.949e-06], [1.000e-14, 2.674e-09], [1.000e-14, 7.953e-09]],
                [[4.719e-05, 2.102e-06], [5.402e-08, 4.347e-10], [1.844e-07, 3.950e-09]],
                [[1.326e-05, 7.659e-07], [3.070e-07, 1.000e-12], [9.961e-07, 7.893e-11]],
                [[3.605e-06, 3.078e-07], [7.789e-07, 1.000e-12], [3.701e-06, 1.000e-12]],
                [[4.718e-06, 2.774e-07], [1.861e-06, 1.000e-12], [8.889e-06, 1.000e-12]],
                [[1.371e-05, 3.268e-07], [4.997e-06, 1.000e-12], [2.188e-05, 1.000e-12]],
            ]),
        ],
        Family::SdQuattroH => &[
            (6400.0, [
                [[2.760e-03, 1.000e-12], [1.000e-14, 1.214e-09], [1.534e-08, 1.148e-09]],
                [[2.907e-04, 2.264e-06], [1.000e-14, 1.087e-09], [2.646e-08, 7.339e-10]],
                [[7.548e-05, 6.352e-07], [4.184e-08, 3.293e-09], [2.728e-07, 1.000e-12]],
                [[2.143e-05, 2.006e-07], [3.466e-07, 6.522e-10], [1.188e-06, 1.000e-12]],
                [[3.454e-05, 1.000e-12], [9.597e-07, 1.000e-12], [2.396e-06, 1.000e-12]],
                [[4.192e-05, 3.131e-09], [4.042e-06, 1.000e-12], [6.496e-06, 1.000e-12]],
                [[3.606e-04, 1.000e-12], [2.588e-05, 1.000e-12], [3.271e-05, 1.000e-12]],
            ]),
        ],

    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_grows_with_iso_and_interpolates() {
        for f in [Family::Merrill, Family::DpQuattro, Family::SdQuattro, Family::SdQuattroH] {
            let lo = expected(f, 100.0).unwrap();
            let mid = expected(f, 3200.0).unwrap();
            let hi = expected(f, 6400.0).unwrap();
            assert!(lo[0][0][0] < mid[0][0][0] && mid[0][0][0] <= hi[0][0][0] * 1.0001, "{f:?}");
            // ISO 100 lies at least a factor 4 (in deviation, at mid grey) below ISO 6400
            let s = |m: &ModelNoise| (m[0][0][0] * 0.18 + m[0][0][1]).sqrt();
            assert!(s(&hi) > 4.0 * s(&lo), "{f:?}");
        }
    }
}
