fn main() {
    // Google Play requires 16 KB page-aligned native libraries (Android 15+ devices). Set here
    // rather than in .cargo/config.toml because the Android build passes its own RUSTFLAGS.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo:rustc-link-arg=-Wl,-z,max-page-size=16384");
        println!("cargo:rustc-link-arg=-Wl,-z,common-page-size=16384");
    }
    tauri_build::build()
}
