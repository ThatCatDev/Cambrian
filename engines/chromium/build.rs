//! On Linux the engine finds Chromium's library beside itself, wherever the
//! two are put. On macOS and Windows it is loaded in other ways.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|system| system == "linux") {
        println!("cargo::rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
    }
}
