//! The browser's picture in the Dock.
//!
//! A program started from an app bundle gets its picture from the bundle.
//! The browser is also run as a bare program (`cargo run`), which has none,
//! so it gives the system its picture itself as it starts.

use std::ffi::c_void;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};

/// The logo on the Dock's own shape of tile, as a PNG. A build for
/// development has one of another colour that says so, to tell the two
/// apart when both are running.
const ICON: &[u8] = if cfg!(debug_assertions) {
    include_bytes!("../assets/icon-debug.png")
} else {
    include_bytes!("../assets/icon.png")
};

/// Shows the browser's picture in the Dock and the app switcher. Call it on
/// the main thread, once the app is running.
pub fn show() {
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
