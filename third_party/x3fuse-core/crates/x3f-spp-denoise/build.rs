// graineo addition: the rayon switch (as in x3f-sys) and the web-only SIMD forms (src/web_simd) for the WebAssembly packages: wasm32 with simd128 and the
// unfused multiply-add (`--cfg graineo_wasm_fast_fma`), as in x3f-sys. Native builds never set it.
fn main() {
    // rayon loops also on wasm32 when it has threads (wasm32-wasip1-threads, or a browser build with shared memory and
    // `-C target-feature=+atomics`); single-threaded wasm keeps the plain loops. Same rule as x3f-sys/build.rs.
    println!("cargo:rustc-check-cfg=cfg(x3f_rayon)");
    let target = std::env::var("TARGET").unwrap_or_default();
    let features = std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default();
    if !target.starts_with("wasm32") || target.ends_with("-threads") || features.split(',').any(|f| f == "atomics") {
        println!("cargo:rustc-cfg=x3f_rayon");
    }
    println!("cargo:rustc-check-cfg=cfg(x3f_web_simd)");
    println!("cargo:rustc-check-cfg=cfg(graineo_wasm_fast_fma)");
    println!("cargo:rustc-check-cfg=cfg(graineo_wasm_scalar_bilateral)");
    let simd128 = features.split(',').any(|f| f == "simd128");
    if target.starts_with("wasm32") && simd128 && std::env::var_os("CARGO_CFG_GRAINEO_WASM_FAST_FMA").is_some() {
        println!("cargo:rustc-cfg=x3f_web_simd");
    }
}
