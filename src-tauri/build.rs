fn main() {
    // Export the drmWaitVBlank override (src/vblank_shim.rs) from the
    // executable so libwebkit2gtk's call resolves to it.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg-bins=-Wl,--export-dynamic-symbol=drmWaitVBlank");
    }
    tauri_build::build()
}
