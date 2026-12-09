//! The request checks of the SPP conversion (moved with it from `x3f-sys`'s `process.rs`).

use std::ptr;

use x3f_sys::{x3f_area16_t, x3f_color_encoding_e_SRGB, x3f_t, Control, ProcessingOptions};

#[test]
fn spp_rejects_custom_denoise_options_before_processing() {
    let defaults = x3f_sys::DenoiseOptions::default();
    for denoise_options in [
        x3f_sys::DenoiseOptions {
            algorithm: x3f_sys::DenoiseAlgorithm::Bm3d,
            ..defaults
        },
        x3f_sys::DenoiseOptions {
            luminance: true,
            ..defaults
        },
        x3f_sys::DenoiseOptions {
            chroma: false,
            ..defaults
        },
        x3f_sys::DenoiseOptions {
            strength: 2.0,
            ..defaults
        },
        x3f_sys::DenoiseOptions {
            nlm: x3f_sys::NlmOptions {
                luma_patch: 5,
                ..defaults.nlm
            },
            ..defaults
        },
        x3f_sys::DenoiseOptions {
            nlm: x3f_sys::NlmOptions {
                chroma_patch: 5,
                ..defaults.nlm
            },
            ..defaults
        },
        x3f_sys::DenoiseOptions {
            nlm: x3f_sys::NlmOptions {
                luma_search: 13,
                ..defaults.nlm
            },
            ..defaults
        },
        x3f_sys::DenoiseOptions {
            nlm: x3f_sys::NlmOptions {
                chroma_search: 13,
                ..defaults.nlm
            },
            ..defaults
        },
    ] {
        let mut x3f: x3f_t = unsafe { std::mem::zeroed() };
        let mut image: x3f_area16_t = unsafe { std::mem::zeroed() };
        let result = unsafe {
            super::get_image_controlled(
                &mut x3f,
                &mut image,
                ptr::null_mut(),
                x3f_color_encoding_e_SRGB,
                1,
                1,
                10,
                1,
                ptr::null_mut(),
                ProcessingOptions {
                    spp_denoise: true,
                    ..ProcessingOptions::default()
                },
                Control::none()
                    .with_denoise_options(denoise_options)
                    .unwrap(),
            )
        };
        assert!(matches!(
            result,
            Err(x3f_sys::Error::InvalidData(
                "SPP denoising requires default denoise options"
            ))
        ));
        assert!(image.buf.is_null());
        assert!(image.data.is_null());
    }
}

