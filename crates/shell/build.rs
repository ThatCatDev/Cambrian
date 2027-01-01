//! On Windows, puts the browser's picture into its program. Explorer, the
//! Start menu and the browser's windows all take it from there.

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/icon-debug.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let variable = |name| std::env::var(name).expect("Cargo sets it");
    let icon = match variable("PROFILE").as_str() {
        "debug" => "icon-debug.ico",
        _ => "icon.ico",
    };
    let icon = Path::new(&variable("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join(icon);
    // gpui gives its windows the picture with the number 1.
    let listed = format!("1 ICON {:?}\n", icon.display().to_string());
    let resources = Path::new(&variable("OUT_DIR")).join("icon.rc");
    std::fs::write(&resources, listed).expect("the build directory can be written to");
    embed_resource::compile_for(&resources, ["browser"], embed_resource::NONE)
        .manifest_optional()
        .expect("the resource compiler puts the picture into the program");
}
