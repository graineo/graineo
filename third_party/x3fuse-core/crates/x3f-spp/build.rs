// graineo addition: the rayon switch of the SPP render.
fn main() {
    // rayon loops also on wasm32 when it has threads (wasm32-wasip1-threads, or a browser build with shared memory and
    // `-C target-feature=+atomics`); single-threaded wasm keeps the plain loops. Same rule as x3f-sys/build.rs.
    println!("cargo:rustc-check-cfg=cfg(x3f_rayon)");
    let target = std::env::var("TARGET").unwrap_or_default();
    let features = std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default();
    if !target.starts_with("wasm32") || target.ends_with("-threads") || features.split(',').any(|f| f == "atomics") {
        println!("cargo:rustc-cfg=x3f_rayon");
    }
}
