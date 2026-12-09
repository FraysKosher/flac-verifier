fn main() {
    // Ensure Cargo re-runs `tauri_build::build()` and regenerates the embedded
    // Windows `.res` / macOS / Linux icon resources whenever icons or config change.
    for path in [
        "icons/icon.ico",
        "icons/icon.png",
        "icons/32x32.png",
        "icons/128x128.png",
        "icons/128x128@2x.png",
        "icons/icon.icns",
        "tauri.conf.json",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    println!("cargo:rerun-if-changed=ui_v3");
    tauri_build::build();
}
