//! Links `CoreAudio` weakly on macOS. cpal's loopback recording, which the app never uses, names
//! `AudioHardwareDestroyProcessTap` (macOS 14.2). Imported strongly, that one symbol stops the app
//! from launching on anything older; `cargo xtask bundle` checks that it is not.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "macos") {
        println!("cargo:rustc-link-arg-bins=-Wl,-weak_framework,CoreAudio");
    }
}
