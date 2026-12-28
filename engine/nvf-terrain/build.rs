//! Shared platform `cfg` flags for `nvf-terrain` (matching `engine/nvforever/build.rs`).

fn main() {
    println!("cargo::rustc-check-cfg=cfg(apple_metal)");
    println!("cargo::rustc-check-cfg=cfg(uikit)");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let abi = std::env::var("CARGO_CFG_TARGET_ABI").unwrap_or_default();
    if os == "macos" || os == "ios" {
        println!("cargo::rustc-cfg=apple_metal");
    }
    if os == "ios" && abi != "macabi" {
        println!("cargo::rustc-cfg=uikit");
    }
}
