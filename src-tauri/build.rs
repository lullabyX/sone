fn main() {
    // Export the overrides in src/vblank_shim.rs from the executable so
    // libwebkit2gtk's calls resolve to them.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        for symbol in ["drmWaitVBlank", "gdk_screen_get_monitor_plug_name"] {
            println!("cargo:rustc-link-arg-bins=-Wl,--export-dynamic-symbol={symbol}");
        }
    }
    tauri_build::build()
}
