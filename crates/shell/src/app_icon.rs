//! The browser's picture: in the Dock on macOS, and on its windows on Linux
//! and Windows.
//!
//! A program started from an app bundle, a desktop entry or the Start menu
//! gets its picture from there. The browser is also run as a bare program
//! (`cargo run`), so it gives the system its picture itself as well. On
//! Windows the picture is inside the program, where `build.rs` puts it.

/// The logo on a tile, as a PNG. A build for
/// development has one of another colour that says so, to tell the two
/// apart when both are running.
const ICON: &[u8] = if cfg!(debug_assertions) {
    include_bytes!("../assets/icon-debug.png")
} else {
    include_bytes!("../assets/icon.png")
};

/// Shows the browser's picture in the Dock and the app switcher. Call it on
/// the main thread, once the app is running.
#[cfg(target_os = "macos")]
pub fn show() {
    use std::ffi::c_void;

    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};

    // SAFETY: the bytes outlive the call that copies them into the data
    // object, and every message is one its receiver answers.
    unsafe {
        let bytes = ICON.as_ptr().cast::<c_void>();
        let data: Retained<AnyObject> =
            msg_send![class!(NSData), dataWithBytes: bytes, length: ICON.len()];
        let image: Option<Retained<AnyObject>> =
            msg_send![msg_send![class!(NSImage), alloc], initWithData: &*data];
        let Some(image) = image else {
            return;
        };
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![&*app, setApplicationIconImage: &*image];
    }
}

/// The browser's picture for its windows.
#[cfg(target_os = "linux")]
pub fn for_windows() -> Option<std::sync::Arc<image::RgbaImage>> {
    let icon = image::load_from_memory(ICON).ok()?;
    Some(std::sync::Arc::new(icon.into_rgba8()))
}
