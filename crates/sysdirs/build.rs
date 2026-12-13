// `no_threads`: a WebAssembly build without threads (wasm32-unknown-unknown, the browser's interface worker). The
// engine's worker (wasm32-wasip1-threads, wasi-threads) does start threads. (`atomics` is not among the target features
// cargo reports for wasip1-threads, so the operating system tells them apart.)
fn main() {
    println!("cargo::rustc-check-cfg=cfg(no_threads)");
    // `browser_ui`: the interface module of the browser version (wasm32-unknown-unknown): no file system of its own,
    // folders the user chose are known by their listing (`vfs::mount_listing`)
    println!("cargo::rustc-check-cfg=cfg(browser_ui)");
    let browser_ui = std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32") && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("unknown");
    if browser_ui {
        println!("cargo::rustc-cfg=no_threads");
        println!("cargo::rustc-cfg=browser_ui");
    }
}
